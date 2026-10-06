use sc_protocol::{
    AsyncCmChannel, AsyncCmChannelFuture, AsyncCmClient, AsyncCmDiscoveryError, AsyncTcpChannel,
    AsyncTcpChannelConfig, AsyncTcpChannelError, CmClientConfig, CmDiscovery, CmEndpoint,
    CmTransport, DiscoveryCandidate, DiscoveryConnectPolicy, DiscoveryFailure, DiscoveryHealth,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Notify;

#[derive(Debug)]
struct StallingFirstChannel {
    inner: AsyncTcpChannel,
    attempts: Arc<Mutex<Vec<String>>>,
    first_started: Arc<Notify>,
}

impl AsyncCmChannel for StallingFirstChannel {
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        self.attempts
            .lock()
            .unwrap()
            .push(endpoint.host().to_owned());
        if endpoint.host() == "stall.invalid" {
            let started = self.first_started.clone();
            return Box::pin(async move {
                started.notify_one();
                std::future::pending().await
            });
        }
        Box::pin(self.inner.connect(endpoint))
    }

    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(self.inner.send(bytes))
    }

    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(self.inner.receive(buffer))
    }

    fn close(&mut self) {
        self.inner.close();
    }

    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_candidate_leaves_a_fair_share_for_a_later_loopback_candidate() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { listener.accept().await.unwrap() });
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let first_started = Arc::new(Notify::new());
    let channel = StallingFirstChannel {
        inner: AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap(),
        attempts: attempts.clone(),
        first_started: first_started.clone(),
    };
    let mut client = AsyncCmClient::new(channel, CmClientConfig::default()).unwrap();
    let first = CmEndpoint::new("stall.invalid", 27017, CmTransport::Tcp).unwrap();
    let second =
        CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp).unwrap();
    let mut discovery = CmDiscovery::new(
        vec![
            DiscoveryCandidate::new(first.clone(), 0),
            DiscoveryCandidate::new(second.clone(), 1),
        ],
        3,
    )
    .unwrap();
    let started_at = tokio::time::Instant::now();
    let connection = tokio::spawn(async move {
        let result = client
            .connect_with_discovery_at(
                &mut discovery,
                DiscoveryConnectPolicy {
                    max_attempts: 2,
                    overall_timeout: Duration::from_secs(10),
                },
                Duration::from_secs(40),
            )
            .await;
        (result, client, discovery)
    });

    first_started.notified().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    let (connected, client, discovery) = connection.await.unwrap();
    let connected = connected.unwrap();

    let elapsed = tokio::time::Instant::now() - started_at;
    assert!(elapsed >= Duration::from_secs(5));
    assert!(elapsed < Duration::from_secs(10));
    assert_eq!(connected.endpoint(), &second);
    assert_eq!(
        *attempts.lock().unwrap(),
        vec!["stall.invalid".to_owned(), address.ip().to_string()]
    );
    assert_eq!(discovery.health(&first).unwrap().failures, 1);
    assert_eq!(
        discovery.health(&second).unwrap(),
        DiscoveryHealth::default()
    );
    assert!(client.is_connected());
    server.await.unwrap();
}

#[derive(Debug)]
struct BlockingChannel {
    connected: bool,
    started: Arc<Notify>,
}

impl AsyncCmChannel for BlockingChannel {
    fn connect<'a>(&'a mut self, _endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        self.connected = true;
        let started = self.started.clone();
        Box::pin(async move {
            started.notify_one();
            std::future::pending().await
        })
    }

    fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn receive<'a>(&'a mut self, _buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(async { Ok(0) })
    }

    fn close(&mut self) {
        self.connected = false;
    }

    fn is_connected(&self) -> bool {
        self.connected
    }
}

#[tokio::test]
async fn cancelling_a_fair_share_connect_still_closes_without_classifying_a_failure() {
    let started = Arc::new(Notify::new());
    let channel = BlockingChannel {
        connected: false,
        started: started.clone(),
    };
    let mut client = AsyncCmClient::new(channel, CmClientConfig::default()).unwrap();
    let endpoint = CmEndpoint::new("candidate.invalid", 27017, CmTransport::Tcp).unwrap();
    let mut discovery =
        CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint.clone(), 0)], 1).unwrap();
    let mut connection = Box::pin(client.connect_with_discovery_at(
        &mut discovery,
        DiscoveryConnectPolicy {
            max_attempts: 1,
            overall_timeout: Duration::from_secs(30),
        },
        Duration::from_secs(70),
    ));

    tokio::select! {
        result = &mut connection => panic!("blocked discovery connect completed: {result:?}"),
        _ = started.notified() => {}
    }
    drop(connection);

    assert!(!client.is_connected());
    assert!(!client.link().channel().is_connected());
    assert_eq!(
        discovery.health(&endpoint).unwrap(),
        DiscoveryHealth::default()
    );
}

#[derive(Debug)]
struct TimeoutThenRefusalChannel {
    attempts: u32,
}

impl AsyncCmChannel for TimeoutThenRefusalChannel {
    fn connect<'a>(&'a mut self, _endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        self.attempts += 1;
        if self.attempts == 1 {
            return Box::pin(std::future::pending());
        }
        Box::pin(async {
            Err(AsyncTcpChannelError::Io(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "later candidate refused",
            )))
        })
    }

    fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn receive<'a>(&'a mut self, _buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(async { Ok(0) })
    }

    fn close(&mut self) {}

    fn is_connected(&self) -> bool {
        false
    }
}

#[tokio::test(start_paused = true)]
async fn a_later_candidate_keeps_its_failure_class_after_an_earlier_share_times_out() {
    let mut client = AsyncCmClient::new(
        TimeoutThenRefusalChannel { attempts: 0 },
        CmClientConfig::default(),
    )
    .unwrap();
    let first = CmEndpoint::new("stall.invalid", 27017, CmTransport::Tcp).unwrap();
    let second = CmEndpoint::new("refuse.invalid", 27018, CmTransport::Tcp).unwrap();
    let mut discovery = CmDiscovery::new(
        vec![
            DiscoveryCandidate::new(first.clone(), 0),
            DiscoveryCandidate::new(second.clone(), 1),
        ],
        3,
    )
    .unwrap();

    let error = client
        .connect_with_discovery(
            &mut discovery,
            DiscoveryConnectPolicy {
                max_attempts: 2,
                overall_timeout: Duration::from_secs(10),
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        AsyncCmDiscoveryError::Candidate {
            candidate,
            failure: DiscoveryFailure::ConnectionRefused,
            ..
        } if candidate == second
    ));
    assert_eq!(discovery.health(&first).unwrap().failures, 1);
    assert_eq!(discovery.health(&second).unwrap().failures, 1);
}
