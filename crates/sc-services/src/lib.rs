//! Bounded typed service invocation over an injected [`sc_session::ProtocolAdapter`].
//!
//! This crate contains no Steam protobufs. The generic service client rejects missing schemas via
//! [`sc_session::SessionError::UnsupportedSchema`], while the content-access module provides the
//! validated host/provider seam that will later receive the approved typed control plane. Its
//! synthetic requests and grants are not claims about any live Steam wire format.

#![forbid(unsafe_code)]

mod content_access;

pub use content_access::{
    AsyncContentAccessClient, AsyncContentAccessProvider, AsyncContentAccessResolver,
    ContentAccessClient, ContentAccessError, ContentAccessFailure, ContentAccessGrant,
    ContentAccessProvider, ContentAccessProviderError, ContentAccessRequest, ContentAccessStage,
    ContentIdentityField,
};

use sc_session::{OutboundRequest, ProtocolAdapter, SessionError};
use sc_transport::{CorrelationTable, RequestId};
use std::collections::BTreeMap;
use std::fmt;

/// A service capability name supplied by an approved adapter.
pub use sc_session::ServiceCapability as Capability;

/// Typed boundary errors, including explicit lack of schema/capability.
#[derive(Debug, Eq, PartialEq)]
pub enum ServiceError {
    Session(SessionError),
    UnsupportedCapability(Capability),
    PayloadTooLarge { actual: u64, limit: u64 },
    TooManyPending { limit: u64 },
    UnknownRequest(RequestId),
    RequestIdExhausted,
}
impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session(e) => e.fmt(f),
            Self::UnsupportedCapability(c) => write!(f, "unsupported capability: {}", c.0),
            Self::PayloadTooLarge { actual, limit } => {
                write!(f, "service payload is {actual} bytes, limit is {limit}")
            }
            Self::TooManyPending { limit } => write!(f, "pending service request limit is {limit}"),
            Self::UnknownRequest(id) => write!(f, "service request {id} is not pending"),
            Self::RequestIdExhausted => f.write_str("service request ID space is exhausted"),
        }
    }
}
impl std::error::Error for ServiceError {}
impl From<SessionError> for ServiceError {
    fn from(value: SessionError) -> Self {
        Self::Session(value)
    }
}

/// A bounded, typed operation without a protocol-specific schema.
#[derive(Clone, Eq, PartialEq)]
pub struct ServiceRequest {
    pub capability: Capability,
    pub body: Vec<u8>,
    pub replayable: bool,
}

impl fmt::Debug for ServiceRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceRequest")
            .field("capability", &self.capability)
            .field("body_len", &self.body.len())
            .field("replayable", &self.replayable)
            .finish()
    }
}

/// Service response bytes are owned and bounded by the caller's configured limit.
#[derive(Clone, Eq, PartialEq)]
pub struct ServiceResponse {
    pub request_id: RequestId,
    pub body: Vec<u8>,
}

impl fmt::Debug for ServiceResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceResponse")
            .field("request_id", &self.request_id)
            .field("body_len", &self.body.len())
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PendingRequest {
    capability: Capability,
    replayable: bool,
}

pub struct ServiceClient<A> {
    adapter: A,
    max_payload: u64,
    max_pending: u64,
    pending: CorrelationTable<PendingRequest>,
    // CorrelationTable intentionally exposes correlation operations, so keep a bounded capability
    // index for the payload-free inspection API.
    pending_capabilities: BTreeMap<RequestId, Capability>,
}

impl<A> fmt::Debug for ServiceClient<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceClient")
            .field("pending_count", &self.pending.len())
            .field("max_payload", &self.max_payload)
            .field("max_pending", &self.max_pending)
            .finish_non_exhaustive()
    }
}

impl<A: ProtocolAdapter> ServiceClient<A> {
    pub fn new(adapter: A, max_payload: u64) -> Self {
        Self::with_max_pending(adapter, max_payload, u64::MAX)
    }

    pub fn with_max_pending(adapter: A, max_payload: u64, max_pending: u64) -> Self {
        Self {
            adapter,
            max_payload,
            max_pending,
            pending: CorrelationTable::new(max_pending),
            pending_capabilities: BTreeMap::new(),
        }
    }

    /// Returns the capability retained for a pending request without exposing its payload.
    pub fn pending_capability(&self, request_id: RequestId) -> Result<&Capability, ServiceError> {
        self.pending_capabilities
            .get(&request_id)
            .ok_or(ServiceError::UnknownRequest(request_id))
    }

    pub fn invoke(&mut self, request: ServiceRequest) -> Result<RequestId, ServiceError> {
        let actual =
            u64::try_from(request.body.len()).map_err(|_| ServiceError::PayloadTooLarge {
                actual: u64::MAX,
                limit: self.max_payload,
            })?;
        if actual > self.max_payload {
            return Err(ServiceError::PayloadTooLarge {
                actual,
                limit: self.max_payload,
            });
        }
        if u64::try_from(self.pending.len()).unwrap_or(u64::MAX) >= self.max_pending {
            return Err(ServiceError::TooManyPending {
                limit: self.max_pending,
            });
        }
        let capability = request.capability.clone();
        let request_id = self
            .pending
            .insert(PendingRequest {
                capability: capability.clone(),
                replayable: request.replayable,
            })
            .map_err(|_| ServiceError::RequestIdExhausted)?;
        let replaced = self.pending_capabilities.insert(request_id, capability);
        debug_assert!(replaced.is_none());
        let result = self.adapter.send(OutboundRequest {
            request_id,
            capability: Some(request.capability),
            payload: request.body,
            replayable: request.replayable,
        });
        match result {
            Ok(()) => Ok(request_id),
            Err(error) => {
                let _ = self.remove_pending(request_id);
                match error {
                    SessionError::UnsupportedSchema { capability } => {
                        Err(ServiceError::UnsupportedCapability(capability))
                    }
                    other => Err(ServiceError::Session(other)),
                }
            }
        }
    }

    pub fn complete(
        &mut self,
        request_id: RequestId,
        body: Vec<u8>,
    ) -> Result<ServiceResponse, ServiceError> {
        let actual = u64::try_from(body.len()).map_err(|_| ServiceError::PayloadTooLarge {
            actual: u64::MAX,
            limit: self.max_payload,
        })?;
        if actual > self.max_payload {
            return Err(ServiceError::PayloadTooLarge {
                actual,
                limit: self.max_payload,
            });
        }
        self.remove_pending(request_id)?;
        Ok(ServiceResponse { request_id, body })
    }

    pub fn cancel(&mut self, request_id: RequestId) -> Result<(), ServiceError> {
        self.remove_pending(request_id)?;
        Ok(())
    }

    fn remove_pending(&mut self, request_id: RequestId) -> Result<(), ServiceError> {
        self.pending
            .remove(request_id)
            .map_err(|_| ServiceError::UnknownRequest(request_id))?;
        self.pending_capabilities.remove(&request_id);
        Ok(())
    }

    pub fn adapter_mut(&mut self) -> &mut A {
        &mut self.adapter
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Synthetic {
        sent: Vec<OutboundRequest>,
        failure: Option<SessionError>,
    }
    impl ProtocolAdapter for Synthetic {
        fn connect(&mut self) -> Result<(), SessionError> {
            Ok(())
        }
        fn send(&mut self, request: OutboundRequest) -> Result<(), SessionError> {
            if let Some(error) = self.failure.take() {
                return Err(error);
            }
            self.sent.push(request);
            Ok(())
        }
        fn close(&mut self) {}
    }
    #[test]
    fn sends_bounded_typed_request_to_injected_adapter() {
        let mut client = ServiceClient::new(
            Synthetic {
                sent: Vec::new(),
                failure: None,
            },
            3,
        );
        let request_id = client
            .invoke(ServiceRequest {
                capability: Capability("synthetic.echo".into()),
                body: vec![1, 2],
                replayable: true,
            })
            .unwrap();
        assert_eq!(request_id, RequestId::new(1));
        assert_eq!(
            client.adapter_mut().sent,
            vec![OutboundRequest {
                request_id,
                capability: Some(Capability("synthetic.echo".into())),
                payload: vec![1, 2],
                replayable: true,
            }]
        );
    }
    #[test]
    fn rejects_oversized_payload() {
        let mut client = ServiceClient::new(
            Synthetic {
                sent: Vec::new(),
                failure: None,
            },
            1,
        );
        assert!(matches!(
            client.invoke(ServiceRequest {
                capability: Capability("x".into()),
                body: vec![1, 2],
                replayable: false
            },),
            Err(ServiceError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn debug_redacts_request_response_and_adapter_payloads() {
        let request = ServiceRequest {
            capability: Capability("synthetic.echo".into()),
            body: b"request-secret".to_vec(),
            replayable: false,
        };
        let response = ServiceResponse {
            request_id: RequestId::new(1),
            body: b"response-secret".to_vec(),
        };
        let outbound = OutboundRequest {
            request_id: RequestId::new(1),
            capability: Some(Capability("synthetic.echo".into())),
            payload: b"adapter-secret".to_vec(),
            replayable: false,
        };

        assert!(!format!("{request:?}").contains("request-secret"));
        assert!(!format!("{response:?}").contains("response-secret"));
        assert!(!format!("{outbound:?}").contains("adapter-secret"));

        let mut client = ServiceClient::new(
            Synthetic {
                sent: Vec::new(),
                failure: None,
            },
            32,
        );
        client
            .invoke(ServiceRequest {
                capability: Capability("synthetic.echo".into()),
                body: b"pending-secret".to_vec(),
                replayable: true,
            })
            .unwrap();
        assert!(!format!("{client:?}").contains("pending-secret"));
    }

    #[test]
    fn allocates_unique_ids_and_rejects_duplicate_completion() {
        let mut client = ServiceClient::with_max_pending(
            Synthetic {
                sent: Vec::new(),
                failure: None,
            },
            8,
            2,
        );
        let first = client.invoke(request("one")).unwrap();
        let second = client.invoke(request("two")).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            client.invoke(request("three")),
            Err(ServiceError::TooManyPending { limit: 2 })
        );

        assert_eq!(client.complete(first, vec![1]).unwrap().request_id, first);
        assert_eq!(
            client.pending_capability(first),
            Err(ServiceError::UnknownRequest(first))
        );
        assert_eq!(
            client.complete(first, vec![1]),
            Err(ServiceError::UnknownRequest(first))
        );
    }

    #[test]
    fn failed_send_rolls_back_pending_registration() {
        let mut client = ServiceClient::with_max_pending(
            Synthetic {
                sent: Vec::new(),
                failure: Some(SessionError::AdapterFailure),
            },
            8,
            1,
        );
        assert_eq!(
            client.invoke(request("first")),
            Err(ServiceError::Session(SessionError::AdapterFailure))
        );
        let failed_id = RequestId::new(1);
        assert_eq!(
            client.pending_capability(failed_id),
            Err(ServiceError::UnknownRequest(failed_id))
        );
        let second = client.invoke(request("second")).unwrap();
        assert_eq!(
            client.pending_capability(second),
            Ok(&Capability("second".into()))
        );
    }

    #[test]
    fn preserves_pending_capability_and_replayable_metadata() {
        let mut client = ServiceClient::with_max_pending(
            Synthetic {
                sent: Vec::new(),
                failure: None,
            },
            8,
            2,
        );
        let completed = client
            .invoke(ServiceRequest {
                capability: Capability("synthetic.completed".into()),
                body: vec![1],
                replayable: true,
            })
            .unwrap();
        assert_eq!(
            client.pending_capability(completed),
            Ok(&Capability("synthetic.completed".into()))
        );
        let pending_debug = format!("{:?}", client.pending);
        assert!(pending_debug.contains("synthetic.completed"));
        assert!(pending_debug.contains("replayable: true"));

        let cancelled = client.invoke(request("synthetic.cancelled")).unwrap();
        assert_eq!(
            client.cancel(cancelled),
            Ok(()),
            "cancelling a pending request should remove its metadata"
        );
        assert_eq!(
            client.pending_capability(cancelled),
            Err(ServiceError::UnknownRequest(cancelled))
        );
        client.complete(completed, vec![2]).unwrap();
        assert_eq!(
            client.pending_capability(completed),
            Err(ServiceError::UnknownRequest(completed))
        );
    }

    #[test]
    fn unsupported_schema_is_a_typed_capability_error() {
        let capability = Capability("synthetic.unsupported".into());
        let mut client = ServiceClient::new(
            Synthetic {
                sent: Vec::new(),
                failure: Some(SessionError::UnsupportedSchema {
                    capability: capability.clone(),
                }),
            },
            8,
        );

        assert_eq!(
            client.invoke(request("synthetic.unsupported")),
            Err(ServiceError::UnsupportedCapability(capability))
        );
    }

    #[test]
    fn oversized_response_does_not_complete_pending_request() {
        let mut client = ServiceClient::new(
            Synthetic {
                sent: Vec::new(),
                failure: None,
            },
            1,
        );
        let request_id = client.invoke(request("response")).unwrap();
        assert!(matches!(
            client.complete(request_id, vec![1, 2]),
            Err(ServiceError::PayloadTooLarge { .. })
        ));
        assert!(client.complete(request_id, vec![1]).is_ok());
    }

    fn request(capability: &str) -> ServiceRequest {
        ServiceRequest {
            capability: Capability(capability.into()),
            body: vec![1],
            replayable: false,
        }
    }
}
