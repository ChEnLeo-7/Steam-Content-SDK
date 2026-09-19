use super::{
    Clock, ConnectionState, HeartbeatDecision, JobId, ProtocolAdapter, ServiceCapability, Session,
    SessionError, SessionEvent,
};
use sc_transport::RequestId;
use std::fmt;

/// A runtime-free controller that composes a session state machine with a host protocol adapter.
///
/// The adapter still owns sockets, framing, TLS, credentials, and message decoding. This type only
/// coordinates lifecycle and bounded request state, making connection/reconnect behavior testable
/// without contacting Steam.
pub struct SessionController<C, A> {
    session: Session<C>,
    adapter: A,
}

impl<C, A> fmt::Debug for SessionController<C, A>
where
    C: fmt::Debug,
    A: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionController")
            .field("session", &self.session)
            .field("adapter", &self.adapter)
            .finish()
    }
}

impl<C, A> SessionController<C, A> {
    /// Creates a controller from an already configured session and host adapter.
    pub fn new(session: Session<C>, adapter: A) -> Self {
        Self { session, adapter }
    }

    /// Returns the session state machine for read-only inspection.
    pub fn session(&self) -> &Session<C> {
        &self.session
    }

    /// Returns the session state machine for advanced lifecycle operations.
    pub fn session_mut(&mut self) -> &mut Session<C> {
        &mut self.session
    }

    /// Returns the host adapter for platform integration or test inspection.
    pub fn adapter_mut(&mut self) -> &mut A {
        &mut self.adapter
    }
}

impl<C: Clock, A: ProtocolAdapter> SessionController<C, A> {
    /// Returns the current connection state.
    pub fn state(&self) -> ConnectionState {
        self.session.state()
    }

    /// Connects the adapter and returns the lifecycle events produced by the attempt.
    pub fn connect(&mut self) -> Result<Vec<SessionEvent>, SessionError> {
        if !matches!(
            self.session.state(),
            ConnectionState::Disconnected | ConnectionState::Reconnecting
        ) {
            return Err(SessionError::InvalidTransition {
                from: self.session.state(),
                to: ConnectionState::Connecting,
            });
        }

        let mut events = Vec::new();
        events.push(self.session.transition(ConnectionState::Connecting)?);
        if let Err(error) = self.adapter.connect() {
            self.adapter.close();
            let _ = self.session.transition(ConnectionState::Disconnected);
            return Err(error);
        }
        events.push(self.session.transition(ConnectionState::Connected)?);
        Ok(events)
    }

    /// Registers and sends one bounded request, rolling back local state if the adapter rejects it.
    pub fn send(
        &mut self,
        payload: Vec<u8>,
        capability: Option<ServiceCapability>,
        replayable: bool,
    ) -> Result<RequestId, SessionError> {
        let request_id = self
            .session
            .register_request(payload, capability, replayable)?;
        let request = match self.session.pending_request(request_id) {
            Ok(request) => request,
            Err(error) => {
                let _ = self.session.cancel(request_id);
                return Err(error);
            }
        };
        if let Err(error) = self.adapter.send(request) {
            let _ = self.session.cancel(request_id);
            return Err(error);
        }
        self.session.note_sent();
        Ok(request_id)
    }

    /// Binds the remote Job ID returned by the protocol adapter.
    pub fn bind_job(&mut self, request_id: RequestId, job_id: JobId) -> Result<(), SessionError> {
        self.session.bind_job(request_id, job_id)
    }

    /// Completes a request and records inbound activity for heartbeat timing.
    pub fn complete(&mut self, job_id: JobId) -> Result<(RequestId, Vec<u8>), SessionError> {
        let result = self.session.complete(job_id)?;
        self.session.note_received();
        Ok(result)
    }

    /// Disconnects the adapter and retains only replayable request state.
    pub fn disconnect(&mut self) -> Vec<(RequestId, super::PendingFailure)> {
        self.adapter.close();
        self.session.disconnect()
    }

    /// Resends all retained replayable requests in their stable request order.
    pub fn replay_pending(&mut self) -> Result<Vec<RequestId>, SessionError> {
        if !matches!(
            self.session.state(),
            ConnectionState::Connected
                | ConnectionState::Authenticating
                | ConnectionState::Authenticated
        ) {
            return Err(SessionError::NotConnected {
                state: self.session.state(),
            });
        }
        let requests = self.session.replayable_requests();
        let mut sent = Vec::new();
        for request in requests {
            let request_id = request.request_id;
            self.adapter.send(request)?;
            self.session.note_sent();
            sent.push(request_id);
        }
        Ok(sent)
    }

    /// Returns the current heartbeat decision from the injected clock.
    pub fn heartbeat(&self) -> HeartbeatDecision {
        self.session.heartbeat()
    }

    /// Closes the adapter and permanently drains all pending session state.
    pub fn close(&mut self) -> Vec<(RequestId, super::PendingFailure)> {
        self.adapter.close();
        self.session.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutboundRequest;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use crate::HeartbeatPolicy;

    #[derive(Clone, Debug)]
    struct TestClock(Rc<Cell<Duration>>);

    impl Clock for TestClock {
        fn now(&self) -> Duration {
            self.0.get()
        }
    }

    #[derive(Debug, Default)]
    struct SyntheticAdapter {
        connect_count: u32,
        close_count: u32,
        sent: Vec<OutboundRequest>,
        connect_failure: bool,
        send_failure: bool,
    }

    impl ProtocolAdapter for SyntheticAdapter {
        fn connect(&mut self) -> Result<(), SessionError> {
            self.connect_count = self.connect_count.saturating_add(1);
            if self.connect_failure {
                return Err(SessionError::AdapterFailure);
            }
            Ok(())
        }

        fn send(&mut self, request: OutboundRequest) -> Result<(), SessionError> {
            if self.send_failure {
                return Err(SessionError::UnsupportedSchema {
                    capability: request
                        .capability
                        .unwrap_or_else(|| ServiceCapability("synthetic.unknown".into())),
                });
            }
            self.sent.push(request);
            Ok(())
        }

        fn close(&mut self) {
            self.close_count = self.close_count.saturating_add(1);
        }
    }

    fn controller(adapter: SyntheticAdapter) -> SessionController<TestClock, SyntheticAdapter> {
        let clock = TestClock(Rc::new(Cell::new(Duration::ZERO)));
        SessionController::new(
            Session::new(
                clock,
                HeartbeatPolicy {
                    interval: Duration::from_secs(1),
                    timeout: Duration::from_secs(3),
                },
                super::super::ReconnectPolicy::default(),
                64,
                4,
            ),
            adapter,
        )
    }

    #[test]
    fn connect_send_bind_complete_and_close_compose_lifecycle() {
        let mut controller = controller(SyntheticAdapter::default());
        assert_eq!(controller.connect().unwrap().len(), 2);
        let request_id = controller
            .send(
                b"request".to_vec(),
                Some(ServiceCapability("synthetic.echo".into())),
                false,
            )
            .unwrap();
        assert_eq!(controller.adapter_mut().sent[0].request_id, request_id);
        assert_eq!(controller.adapter_mut().sent[0].payload, b"request");
        controller.bind_job(request_id, JobId::new(7)).unwrap();
        assert_eq!(
            controller.complete(JobId::new(7)).unwrap(),
            (request_id, b"request".to_vec())
        );
        assert_eq!(
            controller.close(),
            Vec::<(RequestId, super::super::PendingFailure)>::new()
        );
        assert_eq!(controller.state(), ConnectionState::Closed);
        assert_eq!(controller.adapter_mut().close_count, 1);
    }

    #[test]
    fn send_failure_rolls_back_pending_state() {
        let mut controller = controller(SyntheticAdapter {
            send_failure: true,
            ..SyntheticAdapter::default()
        });
        controller.connect().unwrap();
        assert_eq!(
            controller.send(
                b"request".to_vec(),
                Some(ServiceCapability("synthetic.blocked".into())),
                true,
            ),
            Err(SessionError::UnsupportedSchema {
                capability: ServiceCapability("synthetic.blocked".into())
            })
        );
        assert!(controller.session().replayable_requests().is_empty());
    }

    #[test]
    fn disconnect_and_reconnect_replay_capabilities_in_request_order() {
        let mut controller = controller(SyntheticAdapter::default());
        controller.connect().unwrap();
        let first = controller
            .send(
                b"first".to_vec(),
                Some(ServiceCapability("synthetic.first".into())),
                true,
            )
            .unwrap();
        let second = controller
            .send(
                b"second".to_vec(),
                Some(ServiceCapability("synthetic.second".into())),
                true,
            )
            .unwrap();
        controller.bind_job(first, JobId::new(11)).unwrap();
        controller.bind_job(second, JobId::new(12)).unwrap();
        controller.disconnect();
        assert_eq!(controller.state(), ConnectionState::Reconnecting);
        assert_eq!(controller.connect().unwrap().len(), 2);
        controller.adapter_mut().sent.clear();
        assert_eq!(controller.replay_pending().unwrap(), vec![first, second]);
        assert_eq!(
            controller
                .adapter_mut()
                .sent
                .iter()
                .map(|request| request.capability.clone().unwrap())
                .collect::<Vec<_>>(),
            vec![
                ServiceCapability("synthetic.first".into()),
                ServiceCapability("synthetic.second".into())
            ]
        );
    }

    #[test]
    fn connect_failure_returns_adapter_failure_and_restores_disconnected_state() {
        let mut controller = controller(SyntheticAdapter {
            connect_failure: true,
            ..SyntheticAdapter::default()
        });
        assert_eq!(controller.connect(), Err(SessionError::AdapterFailure));
        assert_eq!(controller.state(), ConnectionState::Disconnected);
        assert_eq!(controller.adapter_mut().close_count, 1);
    }
}
