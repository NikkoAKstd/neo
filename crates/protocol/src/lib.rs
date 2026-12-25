//! neo-protocol: single source of truth for the JSON-RPC wire format
//! spoken with the hermes-conduit app (shape of the recorded Python
//! "dashboard" mode). Only what the app reads is modelled; the rest passes
//! through as `serde_json::Value`.

pub mod events;
pub mod rpc;

pub use events::{
    event_frame, event_params, gateway_ready_frame, server_request_frame, ServerRequest,
};
pub use rpc::{
    codes, parse_frame, parse_incoming, response_err, response_ok, salvage_id, Incoming, RpcError,
    RpcId, RpcRequest,
};
