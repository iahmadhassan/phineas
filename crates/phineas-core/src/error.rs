//! The error type shared by the whole library.

/// A [`std::result::Result`] whose error is [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong in `phineas-core`.
///
/// New variants may be added in any release, so a `match` on this type needs a
/// wildcard arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The requested feature is planned but has no implementation.
    #[error("`{feature}` is not implemented yet")]
    NotImplemented {
        /// Name of the missing feature, as the user would type it.
        feature: &'static str,
    },
}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn not_implemented_names_the_feature() {
        let error = Error::NotImplemented { feature: "scan" };
        assert_eq!(error.to_string(), "`scan` is not implemented yet");
    }

    #[test]
    fn error_can_cross_threads() {
        fn assert_bounds<T: std::error::Error + Send + Sync + 'static>() {}
        assert_bounds::<Error>();
    }
}
