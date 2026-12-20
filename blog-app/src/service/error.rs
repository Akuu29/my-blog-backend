use crate::{llm::error::SummaryGeneratorError, query_service::error::QueryServiceError};
use blog_domain::{
    error::ErrorCategory, model::error::RepositoryError, service::error::DomainServiceError,
};

#[derive(Debug, thiserror::Error)]
pub enum UsecaseError {
    #[error("Validation failed: {0}")]
    ValidationFailed(String),
    #[error(transparent)]
    DomainError(#[from] DomainServiceError),
    #[error(transparent)]
    Repository(#[from] RepositoryError),
    #[error(transparent)]
    QueryService(#[from] QueryServiceError),
    #[error("LLM error: {0}")]
    LlmError(#[from] SummaryGeneratorError),
}

impl UsecaseError {
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::ValidationFailed(_) => ErrorCategory::Validation,
            Self::DomainError(e) => e.category(),
            Self::Repository(e) => e.category(),
            Self::QueryService(e) => e.category(),
            Self::LlmError(e) => e.category(),
        }
    }
}
