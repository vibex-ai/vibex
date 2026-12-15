//! OpenAI Responses.

use serde_json::{Map, Value, json};

use crate::error::{GatewayError, GatewayResult};
use crate::ir::{
    CanonicalEvent, CanonicalMessage, CanonicalRequest, CanonicalResponse, CanonicalUsage,
    ContentPart, ImageSource, ReasoningRequest, Role, SamplingParams, StopReason, ToolChoice,
    ToolDefinition,
};
use crate::wire::{
    StreamDecoder, StreamEncoder, ToolCallAccumulator, number_field, object, sse_frame,
    string_field, uint_field,
};

fn content_parts(content: Option<&Value>) -> GatewayResult<Vec<ContentPart>> {
    match content {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(vec![ContentPart::Text(text.clone())]),
        Some(Value::Array(items)) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                match string_field(item, "type").unwrap_or_default() {
                    "input_text" | "output_text" | "text" => parts.push(ContentPart::Text(
                        string_field(item, "text").unwrap_or_default().to_string(),
                    )),
                    "input_image" => {
                        let url = string_field(item, "image_url").unwrap_or_default();
                        parts.push(ContentPart::Image {
                            source: if url.starts_with("data:") {
                                match url
                                    .strip_prefix("data:")
                                    .and_then(|rest| rest.split_once(";base64,"))
                                {
                                    Some((media_type, data)) => ImageSource::Base64 {
                                        media_type: media_type.to_string(),
                                        data: data.to_string(),
                                    },
                                    None => ImageSource::Url(url.to_string()),
                                }
                            } else {
                                ImageSource::Url(url.to_string())
                            },
                        });
                    }
                    "input_file" => {
                        // A Responses file reference is vendor-side state. It is
                        // modelled so a same-protocol passthrough keeps it, and
                        // refused by any translation.
                        let file_id = string_field(item, "file_id")
                            .or_else(|| string_field(item, "file_url"))
                            .unwrap_or_default();
                        parts.push(ContentPart::Image {
                            source: ImageSource::VendorFileId(file_id.to_string()),
                        });
                    }
                    "refusal" => parts.push(ContentPart::Text(
                        string_field(item, "refusal")
                            .unwrap_or_default()
                            .to_string(),
                    )),
                    _ => {}
                }
            }
            Ok(parts)
        }
        Some(_) => Err(GatewayError::MalformedRequest(
            "a Responses content value must be a string or an array".to_string(),
        )),
    }
}

pub fn parse_request(value: &Value) -> GatewayResult<CanonicalRequest> {
    let body = object(value, "a Responses request")?;
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if model.trim().is_empty() {
        return Err(GatewayError::MalformedRequest(
            "a Responses request must name a model".to_string(),
        ));
    }

    let mut system = Vec::new();
    if let Some(instructions) = body.get("instructions") {
        system = content_parts(Some(instructions))?;
    }

    let mut messages = Vec::new();
    let mut pending_reasoning: Vec<ContentPart> = Vec::new();
    match body.get("input") {
        Some(Value::String(text)) => messages.push(CanonicalMessage {
            role: Role::User,
            parts: vec![ContentPart::Text(text.clone())],
        }),
        Some(Value::Array(items)) => {
            for item in items {
                let item_type = string_field(item, "type").unwrap_or("message");
                match item_type {
                    "message" => {
                        let role = match string_field(item, "role") {
                            Some("assistant") => Role::Assistant,
                            _ => Role::User,
                        };
                        let mut parts = content_parts(item.get("content"))?;
                        if role == Role::Assistant && !pending_reasoning.is_empty() {
                            let mut reasoning = std::mem::take(&mut pending_reasoning);
                            reasoning.append(&mut parts);
                            parts = reasoning;
                        }
                        messages.push(CanonicalMessage { role, parts });
                    }
                    "function_call" => {
                        let call = ContentPart::ToolCall {
                            id: string_field(item, "call_id")
                                .or_else(|| string_field(item, "id"))
                                .unwrap_or_default()
                                .to_string(),
                            name: string_field(item, "name").unwrap_or_default().to_string(),
                            arguments: item
                                .get("arguments")
                                .map(parse_arguments)
                                .unwrap_or_else(|| Value::Object(Map::new())),
                        };
                        if let Some(last) = messages.last_mut()
                            && last.role == Role::Assistant
                        {
                            last.parts.push(call);
                            continue;
                        }
                        messages.push(CanonicalMessage {
                            role: Role::Assistant,
                            parts: vec![call],
                        });
                    }
                    "function_call_output" => messages.push(CanonicalMessage {
                        role: Role::User,
                        parts: vec![ContentPart::ToolResult {
                            call_id: string_field(item, "call_id")
                                .unwrap_or_default()
                                .to_string(),
                            content: content_parts(item.get("output"))?,
                            is_error: false,
                        }],
                    }),
                    "reasoning" => {
                        let encrypted =
                            body.get("include")
                                .and_then(Value::as_array)
                                .is_some_and(|include| {
                                    include.iter().any(|entry| {
                                        entry.as_str() == Some("reasoning.encrypted_content")
                                    })
                                });
                        let summary = item
                            .pointer("/summary/0/text")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if encrypted {
                            pending_reasoning.push(ContentPart::Opaque {
                                protocol: vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
                                payload: item.clone(),
                            });
                        } else if !summary.is_empty() {
                            pending_reasoning.push(ContentPart::Reasoning {
                                text: summary.to_string(),
                                signature: None,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }

    let tools = body
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    if string_field(tool, "type") != Some("function") {
                        return None;
                    }
                    Some(ToolDefinition {
                        name: string_field(tool, "name")?.to_string(),
                        description: string_field(tool, "description")
                            .unwrap_or_default()
                            .to_string(),
                        parameters: tool
                            .get("parameters")
                            .cloned()
                            .unwrap_or_else(|| json!({"type": "object"})),
                        strict: tool.get("strict").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let tool_choice = match body.get("tool_choice") {
        Some(Value::String(choice)) if choice == "none" => ToolChoice::None,
        Some(Value::String(choice)) if choice == "required" => ToolChoice::Required,
        Some(Value::Object(choice)) => string_field(&Value::Object(choice.clone()), "name")
            .map(|name| ToolChoice::Named(name.to_string()))
            .unwrap_or(ToolChoice::Auto),
        _ => ToolChoice::Auto,
    };

    let reasoning = body.get("reasoning").unwrap_or(&Value::Null);
    Ok(CanonicalRequest {
        model,
        system,
        messages,
        tools,
        tool_choice,
        parallel_tool_calls: body.get("parallel_tool_calls").and_then(Value::as_bool),
        sampling: SamplingParams {
            temperature: number_field(value, "temperature"),
            top_p: number_field(value, "top_p"),
            max_tokens: uint_field(value, "max_output_tokens"),
            stop: Vec::new(),
        },
        reasoning: ReasoningRequest {
            disabled: matches!(
                reasoning.get("effort").and_then(Value::as_str),
                Some("none")
            ),
            effort: reasoning
                .get("effort")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|effort| effort != "none"),
        },
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        opaque: body
            .get("include")
            .cloned()
            .map(|include| vec![include])
            .unwrap_or_default(),
    })
}

fn parse_arguments(value: &Value) -> Value {
    match value {
        Value::String(raw) => {
            serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.clone()))
        }
        other => other.clone(),
    }
}

/// The content of one user message.
///
/// Only real content belongs here. A `function_call_output` is an *input item*
/// of its own — a sibling of the message, not a content part. Nesting it inside
/// `content` made every vendor that flattens `input` into a Chat-shaped message
/// list reject the whole body (`unknown variant function_call_output, expected
/// one of text, image_url, file`), which is why a turn failed the moment a tool
/// result entered the history and never before.
fn input_item_parts(parts: &[ContentPart]) -> GatewayResult<Vec<Value>> {
    let mut items = Vec::new();
    for part in parts {
        match part {
            ContentPart::Text(text) => {
                items.push(json!({"type": "input_text", "text": text}));
            }
            // A vendor file reference is a content part like any other. It used
            // to be returned as the whole message content, which silently
            // dropped every other part of that message.
            ContentPart::Image { source } => match source {
                ImageSource::VendorFileId(id) => {
                    items.push(json!({"type": "input_file", "file_id": id}));
                }
                source => items.push(json!({
                    "type": "input_image",
                    "image_url": match source {
                        ImageSource::Base64 { media_type, data } => {
                            format!("data:{media_type};base64,{data}")
                        }
                        ImageSource::Url(url) => url.clone(),
                        ImageSource::VendorFileId(_) => unreachable!("handled above"),
                    },
                })),
            },
            ContentPart::ToolResult { .. } => {}
            _ => {}
        }
    }
    Ok(items)
}

/// One `function_call_output` input item, the sibling a tool result has to be.
fn tool_result_item(call_id: &str, content: &[ContentPart]) -> Value {
    json!({
        "type": "function_call_output",
        "call_id": call_id,
        "output": text_of(content),
    })
}

fn text_of(parts: &[ContentPart]) -> Value {
    let text = parts
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");
    Value::String(text)
}

pub fn build_request(request: &CanonicalRequest, _model: &str) -> GatewayResult<Value> {
    let mut body = Map::new();
    let system = request
        .system
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text(text) if !text.is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if !system.is_empty() {
        body.insert("instructions".to_string(), json!(system));
    }

    let mut items = Vec::new();
    for message in &request.messages {
        match message.role {
            Role::User => {
                // A tool result is its own input item, and it has to precede
                // any text that follows it in the same turn — that order is
                // what the vendor matches `call_id` against.
                for part in &message.parts {
                    if let ContentPart::ToolResult {
                        call_id, content, ..
                    } = part
                    {
                        items.push(tool_result_item(call_id, content));
                    }
                }
                let parts = input_item_parts(&message.parts)?;
                if !parts.is_empty() {
                    items.push(json!({"type": "message", "role": "user", "content": parts}));
                }
            }
            Role::Assistant => {
                for part in &message.parts {
                    match part {
                        ContentPart::Text(text) if !text.is_empty() => {
                            items.push(json!({
                                "type": "message",
                                "role": "assistant",
                                "content": [{"type": "output_text", "text": text}],
                            }));
                        }
                        ContentPart::Reasoning { text, .. } if !text.is_empty() => {
                            items.push(json!({
                                "type": "reasoning",
                                "summary": [{"type": "summary_text", "text": text}],
                            }));
                        }
                        ContentPart::Opaque { protocol, payload }
                            if protocol == vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES =>
                        {
                            items.push(payload.clone());
                        }
                        ContentPart::ToolCall {
                            id,
                            name,
                            arguments,
                        } => items.push(json!({
                            "type": "function_call",
                            "call_id": id,
                            "name": name,
                            "arguments": serde_json::to_string(arguments)
                                .unwrap_or_else(|_| "{}".to_string()),
                        })),
                        _ => {}
                    }
                }
            }
        }
    }
    body.insert("input".to_string(), Value::Array(items));
    if !request.tools.is_empty() {
        body.insert(
            "tools".to_string(),
            Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "type": "function",
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                            "strict": tool.strict,
                        })
                    })
                    .collect(),
            ),
        );
        body.insert(
            "tool_choice".to_string(),
            match &request.tool_choice {
                ToolChoice::Auto => json!("auto"),
                ToolChoice::None => json!("none"),
                ToolChoice::Required => json!("required"),
                ToolChoice::Named(name) => json!({"type": "function", "name": name}),
            },
        );
        if let Some(parallel) = request.parallel_tool_calls {
            body.insert("parallel_tool_calls".to_string(), json!(parallel));
        }
    }
    if let Some(temperature) = request.sampling.temperature {
        body.insert("temperature".to_string(), json!(temperature));
    }
    if let Some(top_p) = request.sampling.top_p {
        body.insert("top_p".to_string(), json!(top_p));
    }
    if let Some(max_tokens) = request.sampling.max_tokens {
        body.insert("max_output_tokens".to_string(), json!(max_tokens));
    }
    if let Some(effort) = request.reasoning.effort.as_deref() {
        body.insert("reasoning".to_string(), json!({"effort": effort}));
    }
    body.insert("stream".to_string(), json!(request.stream));
    if !request.opaque.is_empty() {
        body.insert("include".to_string(), request.opaque[0].clone());
    }
    Ok(Value::Object(body))
}

fn usage_from(value: &Value) -> CanonicalUsage {
    CanonicalUsage {
        input_tokens: uint_field(value, "input_tokens").unwrap_or_default(),
        output_tokens: uint_field(value, "output_tokens").unwrap_or_default(),
        cached_read_tokens: value
            .pointer("/input_tokens_details/cached_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        cached_write_tokens: 0,
        reasoning_tokens: value
            .pointer("/output_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
    }
}

pub fn render_response(response: &CanonicalResponse) -> Value {
    let mut output = Vec::new();
    let text = response
        .parts
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");
    if !text.is_empty() {
        output.push(json!({
            "type": "message",
            "id": "msg_0",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": text, "annotations": []}],
        }));
    }
    for part in &response.parts {
        if let ContentPart::ToolCall {
            id,
            name,
            arguments,
        } = part
        {
            output.push(json!({
                "type": "function_call",
                "id": id,
                "call_id": id,
                "name": name,
                "arguments": serde_json::to_string(arguments).unwrap_or_else(|_| "{}".to_string()),
                "status": "completed",
            }));
        }
    }
    json!({
        "id": response.id,
        "object": "response",
        "created_at": crate::wire::now_seconds(),
        "status": "completed",
        "model": response.model,
        "output": output,
        "usage": {
            "input_tokens": response.usage.input_tokens,
            "output_tokens": response.usage.output_tokens,
            "total_tokens": response.usage.total(),
            "input_tokens_details": {"cached_tokens": response.usage.cached_read_tokens},
            "output_tokens_details": {"reasoning_tokens": response.usage.reasoning_tokens},
        },
    })
}

/// Parses one whole Responses reply.
pub fn parse_response(value: &Value) -> GatewayResult<CanonicalResponse> {
    let mut parts = Vec::new();
    if let Some(items) = value.get("output").and_then(Value::as_array) {
        for item in items {
            match string_field(item, "type").unwrap_or_default() {
                "message" => parts.extend(content_parts(item.get("content"))?),
                "reasoning" => {
                    let text = item
                        .pointer("/summary/0/text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !text.is_empty() {
                        parts.push(ContentPart::Reasoning {
                            text: text.to_string(),
                            signature: None,
                        });
                    }
                }
                "function_call" => parts.push(ContentPart::ToolCall {
                    id: string_field(item, "call_id")
                        .or_else(|| string_field(item, "id"))
                        .unwrap_or_default()
                        .to_string(),
                    name: string_field(item, "name").unwrap_or_default().to_string(),
                    arguments: item
                        .get("arguments")
                        .map(parse_arguments)
                        .unwrap_or_else(|| Value::Object(Map::new())),
                }),
                _ => {}
            }
        }
    }
    Ok(CanonicalResponse {
        id: string_field(value, "id").unwrap_or_default().to_string(),
        model: string_field(value, "model").unwrap_or_default().to_string(),
        parts,
        stop: if string_field(value, "status") == Some("incomplete") {
            StopReason::MaxTokens
        } else {
            StopReason::EndTurn
        },
        usage: value
            .get("usage")
            .filter(|usage| !usage.is_null())
            .map(usage_from)
            .unwrap_or_default(),
    })
}

#[derive(Default)]
pub struct ResponsesDecoder {
    tool: ToolCallAccumulator,
    tool_open: bool,
    usage: CanonicalUsage,
    started: bool,
    id: String,
    model: String,
    stopped: bool,
}

impl StreamDecoder for ResponsesDecoder {
    fn decode(&mut self, data: &str) -> GatewayResult<Vec<CanonicalEvent>> {
        let value: Value = serde_json::from_str(data).map_err(|_| GatewayError::Upstream {
            status: 502,
            message: "the upstream sent a Responses event that is not JSON".to_string(),
        })?;
        let event_type = string_field(&value, "type").unwrap_or_default();
        let mut events = Vec::new();
        if event_type.starts_with("response.")
            && let Some(response) = value.get("response")
        {
            if let Some(id) = string_field(response, "id") {
                self.id = id.to_string();
            }
            if let Some(model) = string_field(response, "model") {
                self.model = model.to_string();
            }
            if let Some(usage) = response.get("usage").filter(|usage| !usage.is_null()) {
                self.usage.merge(&usage_from(usage));
                events.push(CanonicalEvent::Usage(self.usage.clone()));
            }
        }
        if !self.started {
            self.started = true;
            events.insert(
                0,
                CanonicalEvent::Start {
                    id: self.id.clone(),
                    model: self.model.clone(),
                    usage: self.usage.clone(),
                },
            );
        }
        match event_type {
            "response.output_text.delta" => {
                if let Some(delta) = string_field(&value, "delta") {
                    events.push(CanonicalEvent::TextDelta(delta.to_string()));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = string_field(&value, "delta") {
                    events.push(CanonicalEvent::ReasoningDelta(delta.to_string()));
                }
            }
            "response.output_item.added" => {
                let item = value.get("item").unwrap_or(&Value::Null);
                if string_field(item, "type") == Some("function_call") {
                    let id = string_field(item, "call_id")
                        .or_else(|| string_field(item, "id"))
                        .unwrap_or_default()
                        .to_string();
                    let name = string_field(item, "name").unwrap_or_default().to_string();
                    self.tool.start(&id, &name);
                    self.tool_open = true;
                    events.push(CanonicalEvent::ToolCallStart { id, name });
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(delta) = string_field(&value, "delta") {
                    self.tool.push_arguments(delta);
                    events.push(CanonicalEvent::ToolCallArgumentsDelta {
                        id: self.tool.id().to_string(),
                        fragment: delta.to_string(),
                    });
                }
            }
            "response.function_call_arguments.done" => {
                if let Some(arguments) = string_field(&value, "arguments") {
                    // The done event may carry a fuller argument object than the
                    // deltas did. Adopting it is safe because nothing was
                    // retracted from the client's view yet.
                    let existing = self.tool.arguments();
                    let done = parse_arguments(&Value::String(arguments.to_string()));
                    if existing != done {
                        self.tool = ToolCallAccumulator::default();
                        self.tool
                            .start(string_field(&value, "call_id").unwrap_or_default(), "");
                        self.tool.push_arguments(arguments);
                    }
                }
            }
            "response.output_item.done" => {
                let item = value.get("item").unwrap_or(&Value::Null);
                if string_field(item, "type") == Some("function_call") && self.tool_open {
                    self.tool_open = false;
                    events.push(CanonicalEvent::ToolCallEnd {
                        id: self.tool.id().to_string(),
                        arguments: self.tool.arguments(),
                    });
                    self.tool = ToolCallAccumulator::default();
                }
            }
            "response.completed" | "response.incomplete" => {
                if !self.stopped {
                    self.stopped = true;
                    let status = value
                        .pointer("/response/status")
                        .and_then(Value::as_str)
                        .unwrap_or("completed");
                    events.push(CanonicalEvent::Stop(if status == "incomplete" {
                        StopReason::MaxTokens
                    } else {
                        StopReason::EndTurn
                    }));
                }
            }
            "response.failed" | "error" => {
                let message = value
                    .pointer("/response/error/message")
                    .or_else(|| value.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .unwrap_or("the upstream reported an error");
                events.push(CanonicalEvent::Error {
                    status: 502,
                    message: message.to_string(),
                });
            }
            _ => {}
        }
        Ok(events)
    }

    fn finish(&mut self) -> GatewayResult<Vec<CanonicalEvent>> {
        let mut events = Vec::new();
        if self.tool_open {
            self.tool_open = false;
            events.push(CanonicalEvent::ToolCallEnd {
                id: self.tool.id().to_string(),
                arguments: self.tool.arguments(),
            });
            self.tool = ToolCallAccumulator::default();
        }
        if !self.stopped {
            self.stopped = true;
            events.push(CanonicalEvent::Stop(StopReason::EndTurn));
        }
        Ok(events)
    }
}

/// Which output item the encoder currently has open.
///
/// A Responses client reads `response.output_item.added` as the start of an
/// item and refuses to see the next one until the previous item reported
/// `response.output_item.done`. The encoder therefore keeps at most one item
/// open and closes it before opening another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenItem {
    Message,
    Reasoning,
    ToolCall,
}

pub struct ResponsesEncoder {
    model: String,
    sequence: u64,
    id: String,
    output_index: u64,
    tool: ToolCallAccumulator,
    open: Option<OpenItem>,
    item_id: String,
    text: String,
    reasoning: String,
    output: Vec<Value>,
    usage: CanonicalUsage,
    started: bool,
    finished: bool,
}

impl ResponsesEncoder {
    pub fn new(model: String) -> Self {
        Self {
            model,
            sequence: 0,
            id: String::new(),
            output_index: 0,
            tool: ToolCallAccumulator::default(),
            open: None,
            item_id: String::new(),
            text: String::new(),
            reasoning: String::new(),
            output: Vec::new(),
            usage: CanonicalUsage::default(),
            started: false,
            finished: false,
        }
    }

    fn frame(&mut self, event: &str, mut payload: Value) -> String {
        if let Some(object) = payload.as_object_mut() {
            object.insert("type".to_string(), json!(event));
            object.insert("sequence_number".to_string(), json!(self.sequence));
        }
        self.sequence += 1;
        sse_frame(Some(event), &payload)
    }

    /// Opens the item of `kind`, closing a different open item first.
    ///
    /// The pair `output_item.added` / `output_item.done` is what a Responses
    /// client tracks; repeating `added` for one item or opening a second item
    /// before the first closed makes the client reject the whole stream
    /// (`response.output_item.added started reasoning before the previous item
    /// ended`).
    fn begin(&mut self, kind: OpenItem) -> String {
        if self.open == Some(kind) {
            return String::new();
        }
        let mut output = self.close();
        let item_id = match kind {
            OpenItem::Message => {
                self.text.clear();
                format!("msg_{}", self.output_index)
            }
            OpenItem::Reasoning => {
                self.reasoning.clear();
                format!("rs_{}", self.output_index)
            }
            OpenItem::ToolCall => {
                if self.tool.id().is_empty() {
                    format!("call_{}", self.output_index)
                } else {
                    self.tool.id().to_string()
                }
            }
        };
        let item = match kind {
            OpenItem::Message => json!({
                "id": item_id,
                "type": "message",
                "role": "assistant",
                "status": "in_progress",
                "content": [],
            }),
            OpenItem::Reasoning => json!({
                "id": item_id,
                "type": "reasoning",
                "summary": [],
            }),
            OpenItem::ToolCall => json!({
                "id": item_id,
                "type": "function_call",
                "call_id": item_id,
                "name": self.tool.name(),
                "arguments": "",
                "status": "in_progress",
            }),
        };
        self.item_id = item_id;
        self.open = Some(kind);
        output.push_str(&self.frame(
            "response.output_item.added",
            json!({"output_index": self.output_index, "item": item}),
        ));
        if kind == OpenItem::Message {
            output.push_str(&self.frame(
                "response.content_part.added",
                json!({
                    "item_id": self.item_id,
                    "output_index": self.output_index,
                    "content_index": 0,
                    "part": {"type": "output_text", "text": "", "annotations": []},
                }),
            ));
        }
        output
    }

    /// Closes the open item, if any, and returns its `done` frames.
    ///
    /// `arguments` overrides the accumulated tool arguments when the canonical
    /// event carried the authoritative object; nothing else uses it. The output
    /// index advances only here, so a completed item is never reused.
    fn close_with(&mut self, arguments: Option<Value>) -> String {
        let Some(kind) = self.open.take() else {
            return String::new();
        };
        let index = self.output_index;
        let id = std::mem::take(&mut self.item_id);
        let mut output = String::new();
        let item = match kind {
            OpenItem::Message => {
                let text = std::mem::take(&mut self.text);
                output.push_str(&self.frame(
                    "response.output_text.done",
                    json!({
                        "item_id": id,
                        "output_index": index,
                        "content_index": 0,
                        "text": text,
                    }),
                ));
                output.push_str(&self.frame(
                    "response.content_part.done",
                    json!({
                        "item_id": id,
                        "output_index": index,
                        "content_index": 0,
                        "part": {"type": "output_text", "text": text, "annotations": []},
                    }),
                ));
                json!({
                    "id": id,
                    "type": "message",
                    "role": "assistant",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": text, "annotations": []}],
                })
            }
            OpenItem::Reasoning => {
                let text = std::mem::take(&mut self.reasoning);
                output.push_str(&self.frame(
                    "response.reasoning_summary_text.done",
                    json!({
                        "item_id": id,
                        "output_index": index,
                        "summary_index": 0,
                        "text": text,
                    }),
                ));
                json!({
                    "id": id,
                    "type": "reasoning",
                    "summary": [{"type": "summary_text", "text": text}],
                })
            }
            OpenItem::ToolCall => {
                let tool = std::mem::take(&mut self.tool);
                let arguments = arguments.unwrap_or_else(|| tool.arguments());
                let raw = serde_json::to_string(&arguments).unwrap_or_else(|_| "{}".to_string());
                output.push_str(&self.frame(
                    "response.function_call_arguments.done",
                    json!({
                        "item_id": id,
                        "output_index": index,
                        "arguments": raw,
                    }),
                ));
                json!({
                    "id": id,
                    "type": "function_call",
                    "call_id": id,
                    "name": tool.name(),
                    "arguments": raw,
                    "status": "completed",
                })
            }
        };
        output.push_str(&self.frame(
            "response.output_item.done",
            json!({"output_index": index, "item": item.clone()}),
        ));
        self.output.push(item);
        self.output_index += 1;
        output
    }

    fn close(&mut self) -> String {
        self.close_with(None)
    }

    /// The terminal `response.*` frame that ends a stream.
    fn terminal(&mut self, reason: &StopReason) -> String {
        let incomplete = *reason == StopReason::MaxTokens;
        let output = std::mem::take(&mut self.output);
        self.frame(
            if incomplete {
                "response.incomplete"
            } else {
                "response.completed"
            },
            json!({"response": {
                "id": self.id,
                "object": "response",
                "model": self.model,
                "status": if incomplete { "incomplete" } else { "completed" },
                "output": output,
                "usage": {
                    "input_tokens": self.usage.input_tokens,
                    "output_tokens": self.usage.output_tokens,
                    "total_tokens": self.usage.total(),
                    "input_tokens_details": {"cached_tokens": self.usage.cached_read_tokens},
                    "output_tokens_details": {"reasoning_tokens": self.usage.reasoning_tokens},
                },
            }}),
        )
    }
}

impl StreamEncoder for ResponsesEncoder {
    fn encode(&mut self, event: &CanonicalEvent) -> GatewayResult<String> {
        Ok(match event {
            CanonicalEvent::Start { id, model, usage } => {
                if self.started {
                    return Ok(String::new());
                }
                self.started = true;
                self.usage.merge(usage);
                self.id = if id.is_empty() {
                    format!("resp_{}", crate::wire::request_fingerprint(id))
                } else {
                    id.clone()
                };
                if !model.is_empty() {
                    self.model = model.clone();
                }
                self.frame(
                    "response.created",
                    json!({"response": {
                        "id": self.id,
                        "object": "response",
                        "model": self.model,
                        "status": "in_progress",
                        "output": [],
                    }}),
                )
            }
            CanonicalEvent::TextDelta(text) => {
                let mut output = self.begin(OpenItem::Message);
                self.text.push_str(text);
                output.push_str(&self.frame(
                    "response.output_text.delta",
                    json!({
                        "item_id": self.item_id,
                        "output_index": self.output_index,
                        "content_index": 0,
                        "delta": text,
                    }),
                ));
                output
            }
            CanonicalEvent::ReasoningStart => self.begin(OpenItem::Reasoning),
            CanonicalEvent::ReasoningDelta(text) => {
                let mut output = self.begin(OpenItem::Reasoning);
                self.reasoning.push_str(text);
                output.push_str(&self.frame(
                    "response.reasoning_summary_text.delta",
                    json!({
                        "item_id": self.item_id,
                        "output_index": self.output_index,
                        "summary_index": 0,
                        "delta": text,
                    }),
                ));
                output
            }
            CanonicalEvent::ReasoningSignature(_) => String::new(),
            CanonicalEvent::ToolCallStart { id, name } => {
                let mut output = self.close();
                self.tool = ToolCallAccumulator::default();
                self.tool.start(id, name);
                output.push_str(&self.begin(OpenItem::ToolCall));
                output
            }
            CanonicalEvent::ToolCallArgumentsDelta { id, fragment } => {
                let mut output = if self.open == Some(OpenItem::ToolCall) {
                    String::new()
                } else {
                    let mut closed = self.close();
                    self.tool.start(id, "");
                    closed.push_str(&self.begin(OpenItem::ToolCall));
                    closed
                };
                self.tool.push_arguments(fragment);
                output.push_str(&self.frame(
                    "response.function_call_arguments.delta",
                    json!({
                        "item_id": self.item_id,
                        "output_index": self.output_index,
                        "delta": fragment,
                    }),
                ));
                output
            }
            CanonicalEvent::ToolCallEnd { arguments, .. } => {
                // The done event carries the authoritative object; the deltas
                // the client saw may have been fragments of it.
                if self.open != Some(OpenItem::ToolCall) {
                    String::new()
                } else {
                    self.close_with(Some(arguments.clone()))
                }
            }
            CanonicalEvent::Usage(usage) => {
                self.usage = usage.clone();
                String::new()
            }
            CanonicalEvent::Stop(reason) => {
                if self.finished {
                    return Ok(String::new());
                }
                self.finished = true;
                let mut output = self.close();
                output.push_str(&self.terminal(reason));
                output
            }
            CanonicalEvent::Error { message, .. } => {
                if self.finished {
                    return Ok(String::new());
                }
                self.finished = true;
                let mut output = self.close();
                output.push_str(&self.frame(
                    "response.failed",
                    json!({"response": {"id": self.id, "status": "failed", "error": {"code": "upstream_error", "message": message}}}),
                ));
                output
            }
        })
    }

    fn finish(&mut self) -> GatewayResult<String> {
        Ok(self.close())
    }

    fn keepalive(&self) -> Option<&'static str> {
        Some("event: response.in_progress\ndata: {\"type\":\"response.in_progress\"}\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_input_items_and_refuses_vendor_files() {
        let request = parse_request(&json!({
            "model": "gpt-5",
            "instructions": "brief",
            "input": [
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "read"}]},
                {"type": "message", "role": "user", "content": [{"type": "input_file", "file_id": "file-abc"}]},
                {"type": "function_call", "call_id": "call-1", "name": "read", "arguments": "{\"path\":\"a\"}"},
                {"type": "function_call_output", "call_id": "call-1", "output": "ok"}
            ],
            "tools": [{"type": "function", "name": "read", "parameters": {"type": "object"}}],
            "max_output_tokens": 64,
            "reasoning": {"effort": "high"}
        }))
        .unwrap();
        assert_eq!(request.system.len(), 1);
        assert_eq!(request.sampling.max_tokens, Some(64));
        assert_eq!(request.reasoning.effort.as_deref(), Some("high"));
        assert!(request.has_vendor_file_image());
    }

    #[test]
    fn builds_instructions_and_function_calls() {
        let request = CanonicalRequest {
            system: vec![ContentPart::Text("brief".into())],
            messages: vec![CanonicalMessage {
                role: Role::Assistant,
                parts: vec![ContentPart::ToolCall {
                    id: "call-1".into(),
                    name: "read".into(),
                    arguments: json!({"path": "a"}),
                }],
            }],
            ..CanonicalRequest::for_model("m")
        };
        let body = build_request(&request, "m").unwrap();
        assert_eq!(body["instructions"], "brief");
        assert_eq!(body["input"][0]["type"], "function_call");
        assert_eq!(body["input"][0]["call_id"], "call-1");
    }

    /// A tool result is an input item, never a part of a message's content.
    ///
    /// The regression this guards is the one that broke every Agent after its
    /// first tool call: a vendor that flattens `input` into Chat-shaped messages
    /// answered `unknown variant function_call_output, expected one of text,
    /// image_url, file` and refused the whole turn.
    #[test]
    fn a_tool_result_is_an_input_item_beside_its_message() {
        let request = CanonicalRequest {
            messages: vec![
                CanonicalMessage {
                    role: Role::User,
                    parts: vec![ContentPart::Text("list the files".into())],
                },
                CanonicalMessage {
                    role: Role::Assistant,
                    parts: vec![ContentPart::ToolCall {
                        id: "call-1".into(),
                        name: "ls".into(),
                        arguments: json!({}),
                    }],
                },
                CanonicalMessage {
                    role: Role::User,
                    parts: vec![ContentPart::ToolResult {
                        call_id: "call-1".into(),
                        content: vec![ContentPart::Text("Cargo.toml".into())],
                        is_error: false,
                    }],
                },
            ],
            ..CanonicalRequest::for_model("m")
        };
        let body = build_request(&request, "m").unwrap();
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[2]["type"], "function_call_output");
        assert_eq!(input[2]["call_id"], "call-1");
        assert_eq!(input[2]["output"], "Cargo.toml");
        // Nothing may nest it: a content array that names it is the bug itself.
        assert!(
            !input.iter().any(|item| {
                item.get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|content| {
                        content
                            .iter()
                            .any(|part| part["type"] == "function_call_output")
                    })
            }),
            "a tool result must not be nested in message content: {body}"
        );
    }

    /// A file reference keeps the rest of its message.
    ///
    /// The encoder used to return the file as the whole content array, so a
    /// message carrying text and a vendor file reached the vendor as a file
    /// alone and the text disappeared.
    #[test]
    fn a_vendor_file_keeps_the_text_beside_it() {
        let request = CanonicalRequest {
            messages: vec![CanonicalMessage {
                role: Role::User,
                parts: vec![
                    ContentPart::Text("read this".into()),
                    ContentPart::Image {
                        source: ImageSource::VendorFileId("file-abc".into()),
                    },
                ],
            }],
            ..CanonicalRequest::for_model("m")
        };
        let body = build_request(&request, "m").unwrap();
        let content = body["input"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[1]["type"], "input_file");
        assert_eq!(content[1]["file_id"], "file-abc");
    }

    #[test]
    fn decodes_a_function_call_stream() {
        let mut decoder = ResponsesDecoder::default();
        let mut events = Vec::new();
        for frame in [
            r#"{"type":"response.created","response":{"id":"resp_1","model":"gpt-5"}}"#,
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-1","name":"read"}}"#,
            r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"path\":"}"#,
            r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"\"a\"}"}"#,
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-1"}}"#,
            r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":9,"output_tokens":4}}}"#,
        ] {
            events.extend(decoder.decode(frame).unwrap());
        }
        assert!(events.iter().any(|event| matches!(
            event,
            CanonicalEvent::ToolCallEnd { arguments, .. }
                if arguments == &json!({"path": "a"})
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            CanonicalEvent::Usage(usage) if usage.output_tokens == 4
        )));
    }

    #[test]
    fn done_event_supersedes_partial_arguments() {
        let mut decoder = ResponsesDecoder::default();
        decoder
            .decode(r#"{"type":"response.output_item.added","item":{"type":"function_call","call_id":"call-1","name":"read"}}"#)
            .unwrap();
        decoder
            .decode(r#"{"type":"response.function_call_arguments.delta","delta":"{\"path\":"}"#)
            .unwrap();
        let events = decoder
            .decode(r#"{"type":"response.function_call_arguments.done","call_id":"call-1","arguments":"{\"path\":\"a\",\"line\":1}"}"#)
            .unwrap();
        let _ = events;
        let finished = decoder.finish().unwrap();
        assert!(finished.iter().any(|event| matches!(
            event,
            CanonicalEvent::ToolCallEnd { arguments, .. }
                if arguments == &json!({"path": "a", "line": 1})
        )));
    }

    #[test]
    fn encoder_emits_named_events_with_sequence_numbers() {
        let mut encoder = ResponsesEncoder::new("gpt-5".into());
        let mut output = String::new();
        output.push_str(
            &encoder
                .encode(&CanonicalEvent::Start {
                    id: "resp_1".into(),
                    model: "gpt-5".into(),
                    usage: CanonicalUsage::default(),
                })
                .unwrap(),
        );
        output.push_str(
            &encoder
                .encode(&CanonicalEvent::TextDelta("hi".into()))
                .unwrap(),
        );
        output.push_str(
            &encoder
                .encode(&CanonicalEvent::Stop(StopReason::EndTurn))
                .unwrap(),
        );
        assert!(output.contains("event: response.created"));
        assert!(output.contains("event: response.output_text.delta"));
        assert!(output.contains("event: response.completed"));
        assert!(output.contains("\"sequence_number\":0"));
    }

    /// The event objects the encoder emitted, in order.
    fn encoded_events(output: &str) -> Vec<Value> {
        output
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).expect("an encoder frame is JSON"))
            .collect()
    }

    /// Every output item is opened once and closed before the next one starts.
    ///
    /// A Responses client rejects the whole stream when a second item starts
    /// while one is still open — `response.output_item.added started reasoning
    /// before the previous item ended`. Repeating `added` for the same item,
    /// which is what the encoder used to do for every text delta, fails the
    /// same way.
    #[test]
    fn encoder_opens_and_closes_every_output_item_in_order() {
        let mut encoder = ResponsesEncoder::new("gpt-5".into());
        let mut output = String::new();
        for event in [
            CanonicalEvent::Start {
                id: "resp_1".into(),
                model: "gpt-5".into(),
                usage: CanonicalUsage::default(),
            },
            CanonicalEvent::ReasoningStart,
            CanonicalEvent::ReasoningDelta("think".into()),
            CanonicalEvent::ReasoningDelta("ing".into()),
            CanonicalEvent::TextDelta("hi".into()),
            CanonicalEvent::TextDelta(" there".into()),
            CanonicalEvent::ToolCallStart {
                id: "call-1".into(),
                name: "read".into(),
            },
            CanonicalEvent::ToolCallArgumentsDelta {
                id: "call-1".into(),
                fragment: "{\"path\":\"a\"}".into(),
            },
            CanonicalEvent::ToolCallEnd {
                id: "call-1".into(),
                arguments: json!({"path": "a"}),
            },
            CanonicalEvent::Stop(StopReason::EndTurn),
        ] {
            output.push_str(&encoder.encode(&event).unwrap());
        }

        let events = encoded_events(&output);
        let mut open: Option<u64> = None;
        let mut opened = Vec::new();
        for event in &events {
            match event["type"].as_str().unwrap_or_default() {
                "response.output_item.added" => {
                    assert!(
                        open.is_none(),
                        "item {} started while item {open:?} was still open: {event}",
                        event["output_index"]
                    );
                    let index = event["output_index"]
                        .as_u64()
                        .expect("an added item names its output index");
                    open = Some(index);
                    opened.push(index);
                }
                "response.output_item.done" => {
                    assert_eq!(
                        open.take(),
                        event["output_index"].as_u64(),
                        "an item closed out of order: {event}"
                    );
                }
                _ => {}
            }
        }
        assert!(open.is_none(), "the stream ended with an open item");
        assert_eq!(
            opened,
            vec![0, 1, 2],
            "one output index per item, in order: {output}"
        );

        // The text item is opened once and every delta lands inside it.
        let text: Vec<_> = events
            .iter()
            .filter(|event| event["type"] == "response.output_text.delta")
            .map(|event| event["delta"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(text, vec!["hi", " there"]);
        assert_eq!(
            events
                .iter()
                .filter(|event| event["type"] == "response.output_item.added"
                    && event["item"]["type"] == "message")
                .count(),
            1
        );

        // The terminal response repeats the items it closed, with their text.
        let completed = events
            .last()
            .filter(|event| event["type"] == "response.completed")
            .expect("the stream ends with response.completed");
        assert_eq!(completed["response"]["output"].as_array().unwrap().len(), 3);
        assert_eq!(
            completed["response"]["output"][1]["content"][0]["text"],
            "hi there"
        );
    }

    /// A stop closes whatever item is still open before the terminal frame.
    #[test]
    fn encoder_closes_an_open_item_on_stop() {
        let mut encoder = ResponsesEncoder::new("gpt-5".into());
        let mut output = String::new();
        for event in [
            CanonicalEvent::Start {
                id: "resp_1".into(),
                model: "gpt-5".into(),
                usage: CanonicalUsage::default(),
            },
            CanonicalEvent::ReasoningStart,
            CanonicalEvent::Stop(StopReason::EndTurn),
        ] {
            output.push_str(&encoder.encode(&event).unwrap());
        }
        let types: Vec<_> = encoded_events(&output)
            .iter()
            .map(|event| event["type"].as_str().unwrap_or_default().to_string())
            .collect();
        let added = types
            .iter()
            .position(|kind| kind == "response.output_item.added")
            .expect("the reasoning item opened");
        let done = types
            .iter()
            .position(|kind| kind == "response.output_item.done")
            .expect("the reasoning item closed");
        let completed = types
            .iter()
            .position(|kind| kind == "response.completed")
            .expect("the stream completed");
        assert!(added < done && done < completed, "{types:?}");
    }

    /// Repeated `Start` and post-terminal `Stop` / `Error` frames are ignored
    /// so a stream never emits two `response.created` events or a
    /// `response.completed` after `response.failed`.
    #[test]
    fn encoder_emits_at_most_one_created_and_one_terminal_event() {
        let mut encoder = ResponsesEncoder::new("gpt-5".into());
        let mut output = String::new();
        for event in [
            CanonicalEvent::Start {
                id: "resp_1".into(),
                model: "gpt-5".into(),
                usage: CanonicalUsage::default(),
            },
            CanonicalEvent::Start {
                id: "resp_2".into(),
                model: "gpt-5".into(),
                usage: CanonicalUsage::default(),
            },
            CanonicalEvent::TextDelta("partial".into()),
            CanonicalEvent::Error {
                status: 502,
                message: "upstream broke".into(),
            },
            CanonicalEvent::Stop(StopReason::EndTurn),
            CanonicalEvent::Stop(StopReason::EndTurn),
        ] {
            output.push_str(&encoder.encode(&event).unwrap());
        }
        output.push_str(&encoder.finish().unwrap());

        let events = encoded_events(&output);
        let types: Vec<_> = events
            .iter()
            .map(|event| event["type"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            types.iter().filter(|&&t| t == "response.created").count(),
            1,
            "{types:?}"
        );
        assert_eq!(
            types.iter().filter(|&&t| t == "response.failed").count(),
            1,
            "{types:?}"
        );
        assert_eq!(
            types.iter().filter(|&&t| t == "response.completed").count(),
            0,
            "must not emit completed after failed: {types:?}"
        );
        assert_eq!(
            types
                .iter()
                .filter(|&&t| t == "response.output_item.done")
                .count(),
            1,
            "the open message must close once before response.failed: {types:?}"
        );
        let failed = events.last().expect("stream ends with response.failed");
        assert_eq!(failed["type"], "response.failed");
        assert_eq!(failed["response"]["id"], "resp_1");
    }

    /// Implicitly closing a tool call clears the accumulator so a subsequent
    /// tool call delta does not inherit stale tool state or lose its own id.
    #[test]
    fn encoder_resets_tool_accumulator_on_implicit_close_and_keeps_delta_id() {
        let mut encoder = ResponsesEncoder::new("gpt-5".into());
        let mut output = String::new();
        for event in [
            CanonicalEvent::Start {
                id: "resp_1".into(),
                model: "gpt-5".into(),
                usage: CanonicalUsage::default(),
            },
            CanonicalEvent::ToolCallStart {
                id: "call-1".into(),
                name: "read".into(),
            },
            CanonicalEvent::ToolCallArgumentsDelta {
                id: "call-1".into(),
                fragment: r#"{"path":"a"}"#.into(),
            },
            // Implicitly close call-1 without a ToolCallEnd.
            CanonicalEvent::TextDelta("middle".into()),
            // A second tool call arriving via arguments delta directly.
            CanonicalEvent::ToolCallArgumentsDelta {
                id: "call-2".into(),
                fragment: r#"{"path":"b"}"#.into(),
            },
            CanonicalEvent::Stop(StopReason::ToolUse),
        ] {
            output.push_str(&encoder.encode(&event).unwrap());
        }

        let events = encoded_events(&output);
        let completed = events
            .last()
            .filter(|event| event["type"] == "response.completed")
            .expect("stream ends with response.completed");
        let items = completed["response"]["output"].as_array().unwrap();
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!(items[0]["type"], "function_call");
        assert_eq!(items[0]["call_id"], "call-1");
        assert_eq!(items[0]["name"], "read");
        assert_eq!(items[0]["arguments"], r#"{"path":"a"}"#);
        assert_eq!(items[1]["type"], "message");
        assert_eq!(items[2]["type"], "function_call");
        assert_eq!(items[2]["call_id"], "call-2");
        assert_eq!(items[2]["name"], "");
        assert_eq!(items[2]["arguments"], r#"{"path":"b"}"#);
    }
}
