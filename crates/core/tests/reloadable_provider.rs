//! A reloadable provider sends new requests to the router put in place last; clones share the slot.

use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use neo_core::llm::{ChatRequest, LlmChunk, LlmError, LlmProvider, ReloadableProvider};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct Count(Arc<AtomicUsize>);

#[async_trait]
impl LlmProvider for Count {
    async fn stream(
        &self,
        _req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Box::pin(stream::empty()))
    }
}

#[tokio::test]
async fn swap_redirects_new_requests_for_every_clone() {
    let (a, b) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let p = ReloadableProvider::new(Count(a.clone()));
    let q = p.clone();
    let _ = q.stream(ChatRequest::default()).await;
    p.swap(Count(b.clone()));
    let _ = q.stream(ChatRequest::default()).await;
    assert_eq!((a.load(Ordering::SeqCst), b.load(Ordering::SeqCst)), (1, 1));
}
