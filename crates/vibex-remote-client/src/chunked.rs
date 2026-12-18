//! Reassembly of chunked RPC answers (`chunked_response_v1`, #61 P4b).
//!
//! A gateway that knows this client reassembles them sends an answer whose
//! JSON is longer than one chunk as `rpc_response_chunk` frames, in order.
//! Everything held here is bounded: the bytes of one answer, its chunk count,
//! the bytes held across all answers, and how long an answer may take to
//! arrive. An answer that breaks a bound or the sequence fails its request;
//! one whose request is no longer waited for (cancelled, timed out, or the
//! connection closed) is dropped.

use std::collections::HashMap;

use vibex_backend::BackendError;
use vibex_core::{
    REMOTE_CHUNKED_RESPONSE_MAX_BYTES, REMOTE_CHUNKED_RESPONSE_MAX_CHUNKS, RemoteJsonMessageV2,
    RemoteRpcResponseChunkV2, RemoteRpcResponseV2,
};

/// Most answer bytes held at once across every answer being reassembled on
/// one connection: two answers of the largest size.
pub(crate) const MAX_BUFFERED_BYTES: usize = 2 * REMOTE_CHUNKED_RESPONSE_MAX_BYTES;

/// Longest an answer may take from its first chunk to its last, the longest
/// RPC timeout class.
pub(crate) const ASSEMBLY_TIMEOUT_MS: i64 = 120_000;

/// What one chunk did to its answer.
#[derive(Debug)]
pub(crate) enum ChunkOutcome {
    /// More chunks are expected.
    Pending,
    /// That was the last chunk: the whole answer.
    Complete(Box<RemoteRpcResponseV2>),
    /// The chunk broke a bound or the sequence; its request fails with this
    /// and anything more of the answer is dropped.
    Failed(BackendError),
}

struct Assembly {
    count: u32,
    next_index: u32,
    total_bytes: usize,
    text: String,
    started_ms: i64,
}

/// The answers one connection is reassembling, by request id.
pub(crate) struct ChunkAssemblies {
    assemblies: HashMap<String, Assembly>,
    buffered: usize,
    max_buffered: usize,
}

impl Default for ChunkAssemblies {
    fn default() -> Self {
        Self {
            assemblies: HashMap::new(),
            buffered: 0,
            max_buffered: MAX_BUFFERED_BYTES,
        }
    }
}

impl ChunkAssemblies {
    /// Adds `chunk` to its answer. The caller has checked that its request
    /// is still waited for.
    pub(crate) fn accept(&mut self, chunk: RemoteRpcResponseChunkV2, now_ms: i64) -> ChunkOutcome {
        let key = chunk.request_id.as_str().to_string();
        match self.add(&key, chunk, now_ms) {
            Ok(Some(text)) => {
                self.remove(&key);
                match serde_json::from_str::<RemoteJsonMessageV2>(&text) {
                    Ok(RemoteJsonMessageV2::RpcResponse(response))
                        if response.request_id.as_str() == key =>
                    {
                        ChunkOutcome::Complete(Box::new(response))
                    }
                    _ => ChunkOutcome::Failed(invalid(
                        "the reassembled answer is not the answer to its request",
                    )),
                }
            }
            Ok(None) => ChunkOutcome::Pending,
            Err(error) => {
                self.remove(&key);
                ChunkOutcome::Failed(error)
            }
        }
    }

    /// The whole text once `chunk` was the last one, `None` while more are
    /// expected.
    fn add(
        &mut self,
        key: &str,
        chunk: RemoteRpcResponseChunkV2,
        now_ms: i64,
    ) -> Result<Option<String>, BackendError> {
        let total_bytes = usize::try_from(chunk.total_bytes).unwrap_or(usize::MAX);
        if chunk.count == 0 || chunk.count > REMOTE_CHUNKED_RESPONSE_MAX_CHUNKS {
            return Err(invalid("the answer has too many chunks"));
        }
        if total_bytes == 0 || total_bytes > REMOTE_CHUNKED_RESPONSE_MAX_BYTES {
            return Err(too_large());
        }
        if chunk.index >= chunk.count {
            return Err(invalid("a chunk is numbered past the answer's end"));
        }
        let assembly = match self.assemblies.get_mut(key) {
            Some(assembly) => {
                if assembly.count != chunk.count || assembly.total_bytes != total_bytes {
                    return Err(invalid("a chunk disagrees with the answer's size"));
                }
                if chunk.index != assembly.next_index {
                    return Err(invalid("a chunk arrived out of order"));
                }
                if now_ms.saturating_sub(assembly.started_ms) > ASSEMBLY_TIMEOUT_MS {
                    return Err(timed_out());
                }
                assembly
            }
            None => {
                if chunk.index != 0 {
                    return Err(invalid("an answer did not start with its first chunk"));
                }
                self.assemblies
                    .entry(key.to_string())
                    .or_insert_with(|| Assembly {
                        count: chunk.count,
                        next_index: 0,
                        total_bytes,
                        text: String::new(),
                        started_ms: now_ms,
                    })
            }
        };
        if assembly.text.len().saturating_add(chunk.data.len()) > assembly.total_bytes {
            return Err(invalid("the chunks are longer than the answer"));
        }
        if self.buffered.saturating_add(chunk.data.len()) > self.max_buffered {
            return Err(too_large());
        }
        self.buffered += chunk.data.len();
        assembly.text.push_str(&chunk.data);
        assembly.next_index += 1;
        if assembly.next_index < assembly.count {
            return Ok(None);
        }
        if assembly.text.len() != assembly.total_bytes {
            return Err(invalid("the chunks are shorter than the answer"));
        }
        // The text leaves the buffer here; `accept` then drops the empty
        // assembly.
        self.buffered = self.buffered.saturating_sub(assembly.text.len());
        Ok(Some(std::mem::take(&mut assembly.text)))
    }

    /// The requests whose answers took longer than [`ASSEMBLY_TIMEOUT_MS`],
    /// dropped here; the caller fails them.
    pub(crate) fn expire(&mut self, now_ms: i64) -> Vec<String> {
        let expired: Vec<String> = self
            .assemblies
            .iter()
            .filter(|(_, assembly)| {
                now_ms.saturating_sub(assembly.started_ms) > ASSEMBLY_TIMEOUT_MS
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in &expired {
            self.remove(key);
        }
        expired
    }

    /// Drops what is held for `request_id` (its request is no longer
    /// waited for).
    pub(crate) fn remove(&mut self, request_id: &str) {
        if let Some(assembly) = self.assemblies.remove(request_id) {
            self.buffered = self.buffered.saturating_sub(assembly.text.len());
        }
    }

    /// Drops everything (the connection closed or was replaced).
    pub(crate) fn clear(&mut self) {
        self.assemblies.clear();
        self.buffered = 0;
    }

    #[cfg(test)]
    pub(crate) fn buffered(&self) -> usize {
        self.buffered
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.assemblies.len()
    }
}

fn invalid(message: &str) -> BackendError {
    BackendError::failed(
        "remote_chunked_response_invalid",
        format!("remote server sent a chunked answer that cannot be reassembled: {message}"),
    )
}

fn too_large() -> BackendError {
    BackendError::failed(
        "remote_chunked_response_too_large",
        "remote server sent a chunked answer larger than this client holds",
    )
}

pub(crate) fn timed_out() -> BackendError {
    BackendError::failed(
        "remote_chunked_response_timeout",
        "remote server did not finish a chunked answer in time",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES, RemoteRpcResultMetadata, RequestId,
        split_rpc_response_chunks,
    };

    fn answer(request_id: &RequestId, text: &str) -> String {
        serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(RemoteRpcResponseV2 {
            request_id: request_id.clone(),
            correlation_id: None,
            payload: Some(serde_json::json!({ "text": text })),
            error: None,
            metadata: RemoteRpcResultMetadata::default(),
            completed_at_ms: 0,
        }))
        .unwrap()
    }

    fn chunks(request_id: &RequestId, text: &str, size: usize) -> Vec<RemoteRpcResponseChunkV2> {
        split_rpc_response_chunks(request_id, text, size).unwrap()
    }

    #[test]
    fn chunks_reassemble_in_order_into_the_answer() {
        let request_id = RequestId::new();
        // Multi-byte characters land on chunk edges.
        let text = answer(&request_id, &"résumé ✓ ".repeat(4096));
        let pieces = chunks(&request_id, &text, 1000);
        assert!(pieces.len() > 10);
        let mut assemblies = ChunkAssemblies::default();
        let last = pieces.len() - 1;
        for (index, chunk) in pieces.into_iter().enumerate() {
            match assemblies.accept(chunk, 0) {
                ChunkOutcome::Pending => assert!(index < last),
                ChunkOutcome::Complete(response) => {
                    assert_eq!(index, last);
                    assert_eq!(response.request_id, request_id);
                    assert_eq!(
                        serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(*response))
                            .unwrap(),
                        text
                    );
                }
                ChunkOutcome::Failed(error) => panic!("{error:?}"),
            }
        }
        assert_eq!(assemblies.len(), 0);
        assert_eq!(assemblies.buffered(), 0);
    }

    #[test]
    fn hostile_chunk_sequences_fail_without_holding_their_bytes() {
        let request_id = RequestId::new();
        let text = answer(&request_id, &"x".repeat(10_000));
        let pieces = chunks(&request_id, &text, 1000);
        let failed = |outcome: ChunkOutcome, code: &str| match outcome {
            ChunkOutcome::Failed(error) => assert_eq!(error.code, code),
            other => panic!("expected {code}, got {other:?}"),
        };
        let invalid = "remote_chunked_response_invalid";

        // Not starting at the first chunk, a gap, a repeat.
        let mut assemblies = ChunkAssemblies::default();
        failed(assemblies.accept(pieces[1].clone(), 0), invalid);
        assert!(matches!(
            assemblies.accept(pieces[0].clone(), 0),
            ChunkOutcome::Pending
        ));
        failed(assemblies.accept(pieces[2].clone(), 0), invalid);
        assert_eq!(assemblies.buffered(), 0, "a failed answer is dropped");
        assert!(matches!(
            assemblies.accept(pieces[0].clone(), 0),
            ChunkOutcome::Pending
        ));
        failed(assemblies.accept(pieces[0].clone(), 0), invalid);

        // A chunk that changes the answer's size, or runs past it.
        let mut assemblies = ChunkAssemblies::default();
        assemblies.accept(pieces[0].clone(), 0);
        let mut resized = pieces[1].clone();
        resized.total_bytes += 1;
        failed(assemblies.accept(resized, 0), invalid);
        let mut assemblies = ChunkAssemblies::default();
        let mut overlong = pieces[0].clone();
        overlong.data.push_str(&"y".repeat(text.len()));
        failed(assemblies.accept(overlong, 0), invalid);

        // An index past the count; a count or size past the limits.
        let mut assemblies = ChunkAssemblies::default();
        let mut past_end = pieces[0].clone();
        past_end.index = past_end.count;
        failed(assemblies.accept(past_end, 0), invalid);
        let mut too_many = pieces[0].clone();
        too_many.count = REMOTE_CHUNKED_RESPONSE_MAX_CHUNKS + 1;
        failed(assemblies.accept(too_many, 0), invalid);
        let mut too_big = pieces[0].clone();
        too_big.total_bytes = REMOTE_CHUNKED_RESPONSE_MAX_BYTES as u64 + 1;
        failed(
            assemblies.accept(too_big, 0),
            "remote_chunked_response_too_large",
        );

        // Chunks that add up to less than they said.
        let mut assemblies = ChunkAssemblies::default();
        let mut short = pieces.clone();
        short.last_mut().unwrap().data.pop();
        let mut outcome = ChunkOutcome::Pending;
        for chunk in short {
            outcome = assemblies.accept(chunk, 0);
        }
        failed(outcome, invalid);

        // Whole, but the answer to another request.
        let other = RequestId::new();
        let mut assemblies = ChunkAssemblies::default();
        let mut outcome = ChunkOutcome::Pending;
        for mut chunk in chunks(&other, &answer(&other, "z"), 64) {
            chunk.request_id = request_id.clone();
            outcome = assemblies.accept(chunk, 0);
        }
        failed(outcome, invalid);
    }

    #[test]
    fn answers_are_bounded_in_time_and_in_bytes_held() {
        let request_id = RequestId::new();
        let text = answer(&request_id, &"x".repeat(10_000));
        let pieces = chunks(&request_id, &text, 1000);

        // A chunk after the deadline fails its answer; `expire` finds the
        // answers nothing more arrived for.
        let mut assemblies = ChunkAssemblies::default();
        assemblies.accept(pieces[0].clone(), 0);
        match assemblies.accept(pieces[1].clone(), ASSEMBLY_TIMEOUT_MS + 1) {
            ChunkOutcome::Failed(error) => {
                assert_eq!(error.code, "remote_chunked_response_timeout")
            }
            other => panic!("{other:?}"),
        }
        assemblies.accept(pieces[0].clone(), 10);
        assert!(assemblies.expire(ASSEMBLY_TIMEOUT_MS).is_empty());
        assert_eq!(
            assemblies.expire(ASSEMBLY_TIMEOUT_MS + 11),
            vec![request_id.as_str().to_string()]
        );
        assert_eq!(assemblies.buffered(), 0);

        // Removing (cancel) and clearing (close) free what was held.
        assemblies.accept(pieces[0].clone(), 0);
        assert_eq!(assemblies.buffered(), pieces[0].data.len());
        assemblies.remove(request_id.as_str());
        assert_eq!((assemblies.len(), assemblies.buffered()), (0, 0));
        assemblies.accept(pieces[0].clone(), 0);
        assemblies.clear();
        assert_eq!((assemblies.len(), assemblies.buffered()), (0, 0));

        // Bytes held across answers are bounded: one more answer that would
        // pass the limit fails instead of being buffered. (A smaller limit
        // than `MAX_BUFFERED_BYTES`, to keep the test light.)
        let chunk_bytes = REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES;
        let limit = 4 * chunk_bytes;
        let mut assemblies = ChunkAssemblies {
            max_buffered: limit,
            ..ChunkAssemblies::default()
        };
        let big = "a".repeat(chunk_bytes);
        let answers = limit / chunk_bytes;
        for _ in 0..answers {
            let chunk = RemoteRpcResponseChunkV2 {
                request_id: RequestId::new(),
                index: 0,
                count: 2,
                total_bytes: (2 * chunk_bytes) as u64,
                data: big.clone(),
            };
            assert!(matches!(assemblies.accept(chunk, 0), ChunkOutcome::Pending));
        }
        assert_eq!(assemblies.buffered(), limit);
        let over = RemoteRpcResponseChunkV2 {
            request_id: RequestId::new(),
            index: 0,
            count: 2,
            total_bytes: (2 * chunk_bytes) as u64,
            data: big,
        };
        match assemblies.accept(over, 0) {
            ChunkOutcome::Failed(error) => {
                assert_eq!(error.code, "remote_chunked_response_too_large")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(assemblies.buffered(), limit);
    }
}
