//! The Jupyter messaging protocol: `<IDS|MSG>` framing and message headers.
//!
//! A multipart Jupyter message is:
//!
//! ```text
//! [identities…] "<IDS|MSG>" signature header parent_header metadata content [buffers…]
//! ```
//!
//! CellCraft connects as `DEALER` to the kernel's `ROUTER`, so it sends no identity frames; the
//! `SUB` socket additionally prefixes the iopub topic. [`decode`] therefore locates the delimiter
//! rather than assuming fixed offsets.
//!
//! The connection file CellCraft writes uses an empty HMAC key (see `connection`), so the
//! signature frame is present but empty. That keeps the framing correct for a kernel we launched
//! ourselves on ephemeral loopback ports without persisting any secret.

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeromq::ZmqMessage;

/// Protocol version spoken by current Jupyter kernels.
pub const PROTOCOL_VERSION: &str = "5.3";
pub const DELIMITER: &[u8] = b"<IDS|MSG>";

/// Message header, as defined by the Jupyter messaging spec.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Header {
    pub msg_id: String,
    pub session: String,
    pub username: String,
    pub date: String,
    pub msg_type: String,
    pub version: String,
}

/// One decoded message.
#[derive(Debug, Clone)]
pub struct JupyterMessage {
    pub header: Header,
    pub parent_header: Map<String, Value>,
    pub metadata: Map<String, Value>,
    pub content: Map<String, Value>,
}

/// Framing failures.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("message is missing the <IDS|MSG> delimiter")]
    MissingDelimiter,
    #[error("message has {found} frames after the delimiter, expected at least 5")]
    Truncated { found: usize },
    #[error("invalid JSON in the {field} frame: {message}")]
    Json { field: &'static str, message: String },
}

impl JupyterMessage {
    /// Build a request with a fresh message id.
    pub fn request(session: &str, msg_type: &str, content: Map<String, Value>) -> Self {
        Self {
            header: Header {
                msg_id: uuid::Uuid::new_v4().to_string(),
                session: session.to_owned(),
                username: "cellcraft".to_owned(),
                date: crate::utils::now_rfc3339(),
                msg_type: msg_type.to_owned(),
                version: PROTOCOL_VERSION.to_owned(),
            },
            parent_header: Map::new(),
            metadata: Map::new(),
            content,
        }
    }

    pub fn msg_id(&self) -> &str {
        &self.header.msg_id
    }

    pub fn msg_type(&self) -> &str {
        &self.header.msg_type
    }

    /// `msg_id` of the message this one replies to, if any.
    pub fn parent_msg_id(&self) -> Option<&str> {
        self.parent_header.get("msg_id").and_then(Value::as_str)
    }

    pub fn content_str(&self, key: &str) -> Option<&str> {
        self.content.get(key).and_then(Value::as_str)
    }

    pub fn content_bool(&self, key: &str) -> Option<bool> {
        self.content.get(key).and_then(Value::as_bool)
    }

    /// Encode into ZeroMQ frames: delimiter, signature, header, parent, metadata, content.
    pub fn encode(&self) -> Result<Vec<Bytes>, ProtocolError> {
        let json = |field: &'static str, value: &Value| -> Result<Bytes, ProtocolError> {
            serde_json::to_vec(value)
                .map(Bytes::from)
                .map_err(|error| ProtocolError::Json {
                    field,
                    message: error.to_string(),
                })
        };
        let header = serde_json::to_value(&self.header).map_err(|error| ProtocolError::Json {
            field: "header",
            message: error.to_string(),
        })?;
        Ok(vec![
            Bytes::from_static(DELIMITER),
            Bytes::new(),
            json("header", &header)?,
            json("parent_header", &Value::Object(self.parent_header.clone()))?,
            json("metadata", &Value::Object(self.metadata.clone()))?,
            json("content", &Value::Object(self.content.clone()))?,
        ])
    }

    pub fn to_zmq(&self) -> Result<ZmqMessage, ProtocolError> {
        let frames = self.encode()?;
        ZmqMessage::try_from(frames).map_err(|_| ProtocolError::MissingDelimiter)
    }

    /// Decode from ZeroMQ frames.
    pub fn decode(frames: &[Bytes]) -> Result<Self, ProtocolError> {
        let delimiter = frames
            .iter()
            .position(|frame| frame.as_ref() == DELIMITER)
            .ok_or(ProtocolError::MissingDelimiter)?;
        let body = &frames[delimiter + 1..];
        if body.len() < 5 {
            return Err(ProtocolError::Truncated { found: body.len() });
        }
        // body[0] is the HMAC signature; with an empty key it is empty.
        let parse = |field: &'static str, frame: &Bytes| -> Result<Map<String, Value>, ProtocolError> {
            if frame.is_empty() {
                return Ok(Map::new());
            }
            serde_json::from_slice::<Value>(frame)
                .map_err(|error| ProtocolError::Json {
                    field,
                    message: error.to_string(),
                })
                .map(|value| value.as_object().cloned().unwrap_or_default())
        };
        let header: Header =
            serde_json::from_slice(&body[1]).map_err(|error| ProtocolError::Json {
                field: "header",
                message: error.to_string(),
            })?;
        Ok(Self {
            header,
            parent_header: parse("parent_header", &body[2])?,
            metadata: parse("metadata", &body[3])?,
            content: parse("content", &body[4])?,
        })
    }

    /// Decode straight from a ZeroMQ message.
    pub fn decode_zmq(message: &ZmqMessage) -> Result<Self, ProtocolError> {
        let frames: Vec<Bytes> = message.iter().cloned().collect();
        Self::decode(&frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, Value)]) -> Map<String, Value> {
        Map::from_iter(pairs.iter().map(|(key, value)| ((*key).to_owned(), value.clone())))
    }

    #[test]
    fn encode_decode_round_trip() {
        let message = JupyterMessage::request(
            "session-1",
            "execute_request",
            map(&[
                ("code", Value::String("1 + 1".into())),
                ("silent", Value::Bool(false)),
            ]),
        );
        let frames = message.encode().expect("encode");
        assert_eq!(frames[0].as_ref(), DELIMITER);
        assert!(frames[1].is_empty(), "empty key means an empty signature");
        let decoded = JupyterMessage::decode(&frames).expect("decode");
        assert_eq!(decoded.header.msg_type, "execute_request");
        assert_eq!(decoded.content_str("code"), Some("1 + 1"));
        assert_eq!(decoded.content_bool("silent"), Some(false));
        assert_eq!(decoded.msg_id(), message.msg_id());
        assert_eq!(decoded.header.version, PROTOCOL_VERSION);
        assert!(decoded.header.date.ends_with('Z'));
    }

    #[test]
    fn iopub_topic_frame_is_tolerated() {
        let message = JupyterMessage::request("s", "status", map(&[("execution_state", Value::String("busy".into()))]));
        let mut frames = vec![Bytes::from_static(b"stream.stdout")];
        frames.extend(message.encode().unwrap());
        let decoded = JupyterMessage::decode(&frames).expect("decode with topic");
        assert_eq!(decoded.msg_type(), "status");
        assert_eq!(decoded.content_str("execution_state"), Some("busy"));
    }

    #[test]
    fn malformed_frames_report_errors() {
        assert!(matches!(
            JupyterMessage::decode(&[Bytes::from_static(b"nope")]),
            Err(ProtocolError::MissingDelimiter)
        ));
        assert!(matches!(
            JupyterMessage::decode(&[Bytes::from_static(DELIMITER), Bytes::new()]),
            Err(ProtocolError::Truncated { found: 1 })
        ));
    }

    #[test]
    fn parent_header_links_replies() {
        let mut reply =
            JupyterMessage::request("s", "execute_reply", map(&[("status", Value::String("ok".into()))]));
        reply.parent_header = map(&[("msg_id", Value::String("abc".into()))]);
        let frames = reply.encode().unwrap();
        let decoded = JupyterMessage::decode(&frames).unwrap();
        assert_eq!(decoded.parent_msg_id(), Some("abc"));
    }
}
