use crate::Payload;
use sonatry_types::CoreResult;
use std::sync::Arc;

pub(crate) type OutputSink = Arc<dyn Fn(&str, &Payload) -> CoreResult<()> + Send + Sync>;
