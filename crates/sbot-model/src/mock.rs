//! Deterministic mock provider for offline demos and contract tests.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use futures_util::stream::{BoxStream, StreamExt};

use crate::ModelProvider;
use crate::error::ModelError;
use crate::types::{ChatRole, CompletionEvent, CompletionRequest, EmbeddingRequest};

/// In-memory provider driven by a scripted queue.
#[derive(Debug)]
pub struct MockProvider {
    id: String,
    scripts: Mutex<VecDeque<Vec<CompletionEvent>>>,
    requests: Mutex<Vec<CompletionRequest>>,
    embedding_requests: Mutex<Vec<EmbeddingRequest>>,
    echo: bool,
    embedding_dim: usize,
}

impl MockProvider {
    /// Empty scripted provider: every call yields `Done`.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            scripts: Mutex::new(VecDeque::new()),
            requests: Mutex::new(Vec::new()),
            embedding_requests: Mutex::new(Vec::new()),
            echo: false,
            embedding_dim: 8,
        }
    }

    /// Provider that echoes the latest user message as a text delta.
    pub fn echo() -> Self {
        Self {
            echo: true,
            ..Self::new("mock")
        }
    }

    /// Provider preloaded with one scripted response per call.
    pub fn scripted(scripts: Vec<Vec<CompletionEvent>>) -> Self {
        Self::scripted_with_id("mock", scripts)
    }

    pub fn scripted_with_id(id: impl Into<String>, scripts: Vec<Vec<CompletionEvent>>) -> Self {
        let provider = Self::new(id);
        {
            let mut queue = lock(&provider.scripts);
            queue.extend(scripts);
        }
        provider
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// Number of dimensions returned by [`Self::embed`].
    pub fn with_embedding_dim(mut self, dimensions: usize) -> Self {
        self.embedding_dim = dimensions;
        self
    }

    /// Append one scripted response.
    pub fn push_script(&self, events: Vec<CompletionEvent>) {
        lock(&self.scripts).push_back(events);
    }

    /// Requests received so far, in order.
    pub fn requests(&self) -> Vec<CompletionRequest> {
        lock(&self.requests).clone()
    }

    /// Embedding requests received so far, in order.
    pub fn embedding_requests(&self) -> Vec<EmbeddingRequest> {
        lock(&self.embedding_requests).clone()
    }

    /// Scripts still queued.
    pub fn queued(&self) -> usize {
        lock(&self.scripts).len()
    }

    fn next_events(&self, request: &CompletionRequest) -> Vec<CompletionEvent> {
        if self.echo {
            let echoed = request
                .messages
                .iter()
                .rev()
                .find(|message| message.role == ChatRole::User)
                .map(|message| message.content_text().to_owned())
                .unwrap_or_default();
            return vec![CompletionEvent::TextDelta(echoed), CompletionEvent::Done];
        }
        lock(&self.scripts)
            .pop_front()
            .unwrap_or_else(|| vec![CompletionEvent::Done])
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[async_trait]
impl ModelProvider for MockProvider {
    fn id(&self) -> &str {
        &self.id
    }

    async fn stream(
        &self,
        request: CompletionRequest,
    ) -> Result<BoxStream<'static, Result<CompletionEvent, ModelError>>, ModelError> {
        lock(&self.requests).push(request.clone());
        let events = self.next_events(&request);
        Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed())
    }

    async fn embed(&self, request: EmbeddingRequest) -> Result<Vec<Vec<f32>>, ModelError> {
        lock(&self.embedding_requests).push(request.clone());
        Ok(request
            .input
            .iter()
            .map(|text| deterministic_vector(text, self.embedding_dim))
            .collect())
    }
}

fn deterministic_vector(input: &str, dimensions: usize) -> Vec<f32> {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        state ^= u64::from(*byte);
        state = state.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (0..dimensions)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 56) as f32) / 255.0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ChatMessage, ToolCall, Usage};
    use serde_json::json;

    async fn collect(
        provider: &MockProvider,
        request: CompletionRequest,
    ) -> Vec<Result<CompletionEvent, ModelError>> {
        let mut stream = provider.stream(request).await.expect("stream");
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn scripted_queue_is_consumed_in_order() {
        let provider = MockProvider::scripted(vec![
            vec![
                CompletionEvent::TextDelta("first".into()),
                CompletionEvent::Usage(Usage {
                    input_tokens: 3,
                    output_tokens: 1,
                    ..Usage::default()
                }),
                CompletionEvent::Done,
            ],
            vec![
                CompletionEvent::ToolCall(ToolCall {
                    id: "call".into(),
                    name: "tool".into(),
                    arguments: json!({ "x": 1 }),
                }),
                CompletionEvent::Done,
            ],
        ]);
        let request = CompletionRequest::new(vec![ChatMessage::user("hi")]);

        let first = collect(&provider, request.clone()).await;
        assert_eq!(first[0], Ok(CompletionEvent::TextDelta("first".into())));
        assert!(matches!(first[1], Ok(CompletionEvent::Usage(_))));
        assert_eq!(provider.queued(), 1);

        let second = collect(&provider, request).await;
        assert!(matches!(second[0], Ok(CompletionEvent::ToolCall(_))));

        let third = collect(&provider, CompletionRequest::default()).await;
        assert_eq!(third, vec![Ok(CompletionEvent::Done)]);
        assert_eq!(provider.requests().len(), 3);
    }

    #[tokio::test]
    async fn echo_returns_latest_user_message() {
        let provider = MockProvider::echo();
        let request = CompletionRequest::new(vec![
            ChatMessage::system("sys"),
            ChatMessage::user("first"),
            ChatMessage::assistant("reply"),
            ChatMessage::user("second"),
        ]);
        let events = collect(&provider, request.clone()).await;
        assert_eq!(
            events,
            vec![
                Ok(CompletionEvent::TextDelta("second".into())),
                Ok(CompletionEvent::Done),
            ]
        );
        assert_eq!(provider.requests(), vec![request]);
    }

    #[tokio::test]
    async fn embeddings_are_deterministic_and_small() {
        let provider = MockProvider::echo().with_embedding_dim(4);
        let request = EmbeddingRequest::new(vec!["alpha".into(), "beta".into()]);
        let vectors = provider.embed(request.clone()).await.expect("embed");
        assert_eq!(vectors.len(), 2);
        assert_eq!(vectors[0].len(), 4);
        assert!(vectors[0].iter().all(|value| (0.0..=1.0).contains(value)));
        assert_ne!(vectors[0], vectors[1]);

        let again = provider.embed(request).await.expect("embed");
        assert_eq!(vectors, again);
        assert_eq!(provider.embedding_requests().len(), 2);
    }
}
