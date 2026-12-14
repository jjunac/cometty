//! Update job failure reasons and their user-facing formatting.

use std::fmt;

use super::bundle::BundleError;
use super::checksum::{ChecksumError, Digest, hex_lower};
use super::limits::RequestKind;

/// Why an update job ended in `Failed`.
///
/// The `Display` text is the reason recorded under the `cometty::update` log
/// target and shown in the Updates settings status line and the notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    // Transport.
    /// A response status other than 200 (or 404 on the release feed).
    Status(u16),
    /// The release metadata is not valid JSON or lacks a required field.
    Parse(String),
    /// A connect, read, or global timeout expired.
    Timeout,
    /// DNS, TLS, connection, or socket I/O failure.
    Network(String),
    /// A redirect pointed at a non-https URL.
    InsecureRedirect,
    /// The redirect limit was exceeded.
    Redirects,
    /// Any other HTTP client error.
    Http(String),
    /// The body for `what` exceeded `cap` bytes.
    TooLarge { what: RequestKind, cap: u64 },

    // Verification.
    /// The checksum file was rejected.
    Checksum(ChecksumError),
    /// The archive's SHA-256 differs from the published digest.
    Digest { expected: Digest, actual: Digest },

    // Staging.
    /// The extracted bundle failed validation.
    Bundle(BundleError),
    /// The extraction tool failed.
    Extract(String),
    /// A staging file system operation failed.
    Io(String),

    // Install.
    /// A worker thread could not be started.
    Spawn(String),
    /// An update worker thread panicked.
    WorkerPanicked,
    /// The install job could not copy or swap the bundle.
    Install(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(code) => write!(f, "server returned HTTP status {code}"),
            Self::Parse(msg) => write!(f, "invalid release metadata: {msg}"),
            Self::Timeout => f.write_str("request timed out"),
            Self::Network(msg) => write!(f, "network error: {msg}"),
            Self::InsecureRedirect => f.write_str("refused a redirect to a non-https URL"),
            Self::Redirects => f.write_str("too many redirects"),
            Self::Http(msg) => write!(f, "HTTP error: {msg}"),
            Self::TooLarge { what, cap } => {
                write!(f, "{} exceeded the {cap}-byte limit", request_label(*what))
            }
            Self::Checksum(err) => match err {
                ChecksumError::Format => {
                    f.write_str("checksum file is not a single `<sha256>  <name>` line")
                }
                ChecksumError::NameMismatch { found } => {
                    write!(f, "checksum file names {found:?}, not the archive")
                }
            },
            Self::Digest { expected, actual } => write!(
                f,
                "SHA-256 mismatch: expected {}, got {}",
                hex_lower(expected),
                hex_lower(actual)
            ),
            Self::Bundle(err) => write!(f, "invalid bundle: {}", bundle_reason(err)),
            Self::Extract(msg) => write!(f, "extraction failed: {msg}"),
            Self::Io(msg) => write!(f, "file system error: {msg}"),
            Self::Spawn(msg) => write!(f, "could not start: {msg}"),
            Self::WorkerPanicked => f.write_str("update worker panicked"),
            Self::Install(msg) => write!(f, "install failed: {msg}"),
        }
    }
}

impl From<ChecksumError> for Failure {
    fn from(err: ChecksumError) -> Self {
        Self::Checksum(err)
    }
}

impl From<BundleError> for Failure {
    fn from(err: BundleError) -> Self {
        Self::Bundle(err)
    }
}

/// What a capped request was fetching, for log lines.
fn request_label(kind: RequestKind) -> &'static str {
    match kind {
        RequestKind::Feed => "release metadata",
        RequestKind::Checksum => "checksum file",
        RequestKind::Archive => "archive",
    }
}

/// The rule a rejected bundle broke, for log lines.
fn bundle_reason(err: &BundleError) -> String {
    match err {
        BundleError::TopLevel => "top level is not exactly one Cometty.app".into(),
        BundleError::MissingExecutable => "Contents/MacOS/cometty is missing".into(),
        BundleError::NotExecutable => {
            "Contents/MacOS/cometty is not an executable regular file".into()
        }
        BundleError::MissingPlist => "Contents/Info.plist is missing or unreadable".into(),
        BundleError::UnsupportedPlist => "Contents/Info.plist is a binary plist".into(),
        BundleError::Identifier { found } => format!("CFBundleIdentifier is {found:?}"),
        BundleError::Version { found } => format!("CFBundleShortVersionString is {found:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_includes_status_cap_and_both_digests() {
        assert!(Failure::Status(503).to_string().contains("503"));

        let cap = 2 * 1024 * 1024;
        let too_large = Failure::TooLarge {
            what: RequestKind::Feed,
            cap,
        }
        .to_string();
        assert!(too_large.contains(&cap.to_string()), "{too_large}");

        let expected = Digest([0xab; 32]);
        let actual = Digest([0x01; 32]);
        let digest = Failure::Digest { expected, actual }.to_string();
        assert!(digest.contains(&"ab".repeat(32)), "{digest}");
        assert!(digest.contains(&"01".repeat(32)), "{digest}");
    }
}
