//! Streaming, guidance-only inference. No tools or desktop action interface.
mod codex;
pub use codex::check_codex;
mod ollama;
pub use ollama::Ollama;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{future::Future, time::Duration};
use waypilot_core::{
    annotations::{GuidancePlan, GuidanceStep},
    policy::ProviderLocality,
    worker::Cancellation,
};
use waypilot_grounding::marks::{Mark, MarkedFrame};
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    #[error("Install the Codex CLI and ensure codex is on PATH.")]
    NoCodex,
    #[error("Run codex login and choose Sign in with ChatGPT. API key login is not supported.")]
    Login,
    #[error("Approve sending this question, frame and labels to OpenAI first.")]
    Consent,
    #[error("Could not prepare a private workspace in /dev/shm.")]
    Workspace,
    #[error("Codex request failed. Check CLI version, connection and ChatGPT plan limits.")]
    CodexFailed,
    #[error("Ollama is offline. Start the local server on 127.0.0.1:11434.")]
    Offline,
    #[error("Install the selected model locally first. Run waypilot providers list.")]
    Missing,
    #[error("Remote and cloud models are disabled for desktop guidance.")]
    NotLocal,
    #[error("This model does not advertise vision support.")]
    NoVision,
    #[error("The local server rejected the request. Check model and structured output support.")]
    Rejected,
    #[error("The model returned invalid or incomplete guidance. Try a different vision model.")]
    Invalid,
    #[error("Model request timed out.")]
    Timeout,
    #[error("Request cancelled.")]
    Cancelled,
    #[error("The question must contain 1 to 4096 characters.")]
    Question,
}

#[derive(Debug, Serialize)]
pub struct Model {
    pub name: String,
    pub locality: ProviderLocality,
    pub vision: bool,
}

pub struct Input<'a> {
    pub question: &'a str,
    pub png: &'a [u8],
    pub elements: &'a [Mark],
}

pub type Delta<'a> = dyn FnMut(&str) + Send + 'a;

#[async_trait::async_trait]
pub trait InferenceProvider {
    async fn infer(
        &self,
        model: &str,
        input: Input<'_>,
        delta: &mut Delta<'_>,
    ) -> Result<Advice, ProviderError>;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Advice {
    summary: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    instruction: String,
    target_element_id: Option<usize>,
    fallback_box_1000: Option<[u16; 4]>,
    confidence: f32,
}

impl Advice {
    fn parse(text: &str) -> Result<Self, ProviderError> {
        let plan: Self = serde_json::from_str(text).map_err(|_| ProviderError::Invalid)?;
        let valid = |s: &str| {
            !s.trim().is_empty() && s.chars().count() <= 500 && !s.chars().any(|c| c.is_control())
        };
        if !valid(&plan.summary)
            || !(1..=8).contains(&plan.steps.len())
            || plan
                .steps
                .iter()
                .any(|s| !valid(&s.instruction) || !(0.0..=1.0).contains(&s.confidence))
        {
            return Err(ProviderError::Invalid);
        }
        Ok(plan)
    }

    fn resolve(self, frame: &MarkedFrame, provider: &Request) -> GuidancePlan {
        let (w, h) = frame.size();
        let steps = self
            .steps
            .into_iter()
            .enumerate()
            .map(|(index, step)| {
                let bounds = frame.resolve(
                    step.target_element_id,
                    step.fallback_box_1000,
                    step.confidence,
                );
                let rationale = if let Some(rect) = bounds {
                    let (x, y) = rect.center();
                    let source = if step.target_element_id.is_some() {
                        "Shared frame"
                    } else {
                        "Estimated region"
                    };
                    format!(
                        "{source}: {:.0}% from left, {:.0}% from top",
                        x * 100. / w as f64,
                        y * 100. / h as f64
                    )
                } else {
                    "Verbal guidance only · no confirmed target in this frame".into()
                };
                // The portal node is not a compositor address. Never draw on the
                // focused application using a different window's coordinates.
                GuidanceStep {
                    index: index as u32 + 1,
                    instruction: step.instruction,
                    rationale,
                    annotations: vec![],
                    snapshot_target: bounds
                        .map(|rect| frame.highlight(rect, step.target_element_id)),
                }
            })
            .collect();
        GuidancePlan {
            summary: format!("{} — {}", provider.label(), self.summary),
            provider_label: match provider {
                Request::Ollama(model) => format!("local/ollama/{model}"),
                Request::Codex(_) => "cloud/openai/codex".into(),
            },
            steps,
        }
    }
}

/// Drive network I/O on the existing inspection worker. Dropping the future on
/// cancellation closes the HTTP stream, even when the model is still loading.
fn run<T>(
    cancel: &Cancellation,
    request: impl Future<Output = Result<T, ProviderError>>,
) -> Result<T, ProviderError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ProviderError::Offline)?;
    runtime.block_on(async {
        let stopped = async {
            while cancel.check().is_ok() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {biased;
            _=stopped=>Err(ProviderError::Cancelled),
            result=request=>result,
        }
    })
}

pub enum Request {
    Ollama(String),
    Codex(waypilot_core::policy::CloudConsentGate),
}
impl Request {
    pub fn label(&self) -> String {
        match self {
            Self::Ollama(model) => format!("Local Ollama · {model}"),
            Self::Codex(_) => "Cloud · ChatGPT via Codex".into(),
        }
    }
}

pub fn guide(
    provider: Request,
    question: &str,
    frame: &MarkedFrame,
    cancel: &Cancellation,
) -> Result<GuidancePlan, ProviderError> {
    let input = Input {
        question,
        png: frame.png(),
        elements: frame.elements(),
    };
    // Partial JSON must never become visible guidance before validation.
    let advice = match &provider {
        Request::Ollama(model) => run(cancel, Ollama::default().infer(model, input, &mut |_| {})),
        Request::Codex(consent) => run(
            cancel,
            codex::Codex {
                consent,
                executable: std::path::Path::new("codex"),
            }
            .infer("", input, &mut |_| {}),
        ),
    }?;
    cancel.check().map_err(|_| ProviderError::Cancelled)?;
    Ok(advice.resolve(frame, &provider))
}
