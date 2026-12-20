use blog_domain::model::error::RepositoryError;

/// Convert an error of a write query that returns the written row (`RETURNING`).
/// A unique constraint violation means that the resource already exists.
pub(crate) fn map_write_error(error: sqlx::Error) -> RepositoryError {
    match error {
        sqlx::Error::RowNotFound => RepositoryError::NotFound,
        sqlx::Error::Database(e) if e.is_unique_violation() => RepositoryError::Conflict,
        e => RepositoryError::Unknown(Box::new(e)),
    }
}
