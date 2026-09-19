//! Engine lifecycle, capability reporting, and ordered shutdown.
//!
//! This example is offline and provider-free: it shows what a host can rely on before any Steam or
//! CDN work exists, and what stays explicitly unsupported until a provider is configured.
//!
//! Run with:
//!
//! ```sh
//! cargo run -p sc-content --example engine_lifecycle
//! ```

use sc_content::{
    Capability, CapabilityState, ContentEngine, ContentEngineOptions, PlatformPort,
    PlatformPortReport,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Required platform ports are validated before any network work could start.
    let incomplete = PlatformPortReport::new(vec![PlatformPort::StorageRoot]);
    let rejected =
        ContentEngine::new(ContentEngineOptions::default().with_platform_ports(incomplete));
    let error = match rejected {
        Ok(_) => return Err("incomplete platform wiring must be rejected".into()),
        Err(error) => error,
    };
    println!("incomplete platform wiring rejected: {error}");

    let engine = ContentEngine::new(ContentEngineOptions::default())?;
    let capabilities = engine.capabilities();
    println!("api version {}", capabilities.api_version);
    for descriptor in &capabilities.capabilities {
        println!(
            "  {:<32} state={:<11} maturity={:<12} available={} ({})",
            descriptor.capability.as_str(),
            descriptor.state_label(),
            descriptor.maturity_label(),
            descriptor.is_available(),
            descriptor.note,
        );
        assert!(
            descriptor.is_consistent(),
            "a capability report must never contradict itself"
        );
    }

    // Engine-owned behavior works now; provider-backed control planes say so explicitly instead of
    // pretending to be unavailable or silently failing later.
    assert_eq!(
        capabilities.get(Capability::EngineLifecycle).unwrap().state,
        CapabilityState::Implemented
    );
    assert_eq!(
        capabilities
            .get(Capability::SessionControlPlane)
            .unwrap()
            .state,
        CapabilityState::Blocked
    );

    let mut events = engine.events();
    engine.start()?;
    println!("engine started: {:?}", engine.state());

    // Without a session provider, the operation is unsupported rather than fabricated.
    let unsupported = match engine.session().state() {
        Ok(state) => return Err(format!("a provider-free engine reported {state:?}").into()),
        Err(error) => error,
    };
    println!("session state without a provider: {unsupported}");

    // Shutdown is idempotent and publishes a terminal event.
    engine.close()?;
    engine.close()?;
    println!("engine closed: {:?}", engine.state());
    while let Ok(event) = events.try_recv() {
        println!("event: {event:?}");
    }
    Ok(())
}
