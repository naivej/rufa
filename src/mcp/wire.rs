//! Encode typed successes directly into a JSON object and keep rmcp's normal
//! request parsing, framing, cancellation, error and protocol handling.
use rmcp::{
    RoleServer,
    handler::server::tool::IntoCallToolResult,
    model::{CallToolResponse, CallToolResult, JsonRpcMessage, ServerResult},
    service::{RxJsonRpcMessage, ServiceRole, TxJsonRpcMessage},
    transport::{Transport, async_rw::AsyncRwTransport},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};

// All successful Rufa tools return objects. Only this module uses the string
// variant inside rmcp to hold encoded bytes until the outer envelope is ready.
pub(super) struct Json<T>(pub(super) T);

impl<T: Serialize + JsonSchema + 'static> IntoCallToolResult for Json<T> {
    fn into_call_tool_result(self) -> Result<CallToolResponse, rmcp::ErrorData> {
        let encoded = serde_json::to_string(&self.0).map_err(|error| {
            rmcp::ErrorData::internal_error(
                format!("Failed to serialize tool result: {error}"),
                None,
            )
        })?;
        Ok(success(encoded))
    }
}

pub(super) fn success(encoded: String) -> CallToolResponse {
    let mut result = CallToolResult::success(Vec::new());
    result.structured_content = Some(Value::String(encoded));
    result.into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Reply {
    #[serde(skip_deserializing)]
    Tool {
        #[serde(flatten)]
        envelope: CallToolResult,
        #[serde(rename = "structuredContent")]
        body: Box<RawValue>,
    },
    #[cfg(rufa_bundled_tools)]
    #[serde(skip_deserializing)]
    List {
        #[serde(flatten)]
        envelope: rmcp::model::JsonObject,
        tools: Vec<std::sync::Arc<RawValue>>,
    },
    Standard(Box<ServerResult>),
}

impl<T> Stdio<T> {
    fn reply(&self, mut result: ServerResult) -> std::io::Result<Reply> {
        #[cfg(rufa_bundled_tools)]
        if let ServerResult::ListToolsResult(list) = &mut result {
            let tools = self.tools.encoded(&list.tools)?;
            list.tools.clear();
            // Preserve the negotiated fields from rmcp, including future ones.
            let Value::Object(mut envelope) = serde_json::to_value(list)? else {
                return Err(std::io::Error::other("expected a tool list object"));
            };
            envelope.remove("tools");
            return Ok(Reply::List { envelope, tools });
        }
        if let ServerResult::CallToolResult(envelope) = &mut result
            && envelope.is_error != Some(true)
            && let Some(Value::String(body)) =
                envelope.structured_content.take_if(|v| v.is_string())
        {
            // Validate the complete value before handing anything to the writer.
            let body = RawValue::from_string(body)?;
            Ok(Reply::Tool {
                envelope: std::mem::take(envelope),
                body,
            })
        } else {
            Ok(Reply::Standard(Box::new(result)))
        }
    }
}

// This role selects only the outbound result encoder on the byte transport.
// The service always uses RoleServer, including version negotiation.
#[derive(Debug, Clone, Copy)]
struct Encoding;
impl ServiceRole for Encoding {
    type Req = <RoleServer as ServiceRole>::Req;
    type Resp = Reply;
    type Not = <RoleServer as ServiceRole>::Not;
    type PeerReq = <RoleServer as ServiceRole>::PeerReq;
    type PeerResp = <RoleServer as ServiceRole>::PeerResp;
    type PeerNot = <RoleServer as ServiceRole>::PeerNot;
    type Info = <RoleServer as ServiceRole>::Info;
    type PeerInfo = <RoleServer as ServiceRole>::PeerInfo;
    type InitializeError = <RoleServer as ServiceRole>::InitializeError;
    const IS_CLIENT: bool = false;
}

struct Stdio<T> {
    inner: T,
    #[cfg(rufa_bundled_tools)]
    tools: super::tool_catalog::Published,
}

pub(super) fn transport(
    input: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    output: impl tokio::io::AsyncWrite + Unpin + Send + 'static,
    #[cfg(rufa_bundled_tools)] tools: super::tool_catalog::Published,
) -> impl Transport<RoleServer, Error = std::io::Error> {
    Stdio {
        #[cfg(rufa_bundled_tools)]
        tools,
        inner: AsyncRwTransport::<Encoding, _, _>::new(input, output)
            .with_max_line_length(rufa::preview::MAX_INPUT_LINE_BYTES),
    }
}

impl<T: Transport<Encoding, Error = std::io::Error>> Transport<RoleServer> for Stdio<T> {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        use JsonRpcMessage::*;
        let item = match item {
            Response(r) => self
                .reply(r.result)
                .map(|value| JsonRpcMessage::response(value, r.id)),
            Request(r) => Ok(Request(r)),
            Notification(n) => Ok(Notification(n)),
            Error(e) => Ok(Error(e)),
        };
        let sent = item.map(|msg| self.inner.send(msg));
        async move { sent?.await }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        self.inner.receive().await
    }

    async fn close(&mut self) -> std::io::Result<()> {
        self.inner.close().await
    }
}
