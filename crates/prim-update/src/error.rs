//! What can go wrong, in words a person can act on. Tests match on `kind`; people read `Display`.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Not running from an installed copy: nothing to say.
    NotInstalled,
    /// The install to replace could not be established as the running one.
    Identity,
    /// The saved update state is unreadable; nothing is reset.
    State,
    /// Signed metadata is past its expiry date.
    Expired,
    /// The feed is older than what this install has already seen.
    Behind,
    /// A signature, threshold or key check failed.
    Signature,
    /// The feed could not be reached, or is mid-publish (a CDN serving some of the new files).
    Unreachable,
    /// The feed carries other channels, not ours.
    WrongChannel,
    /// A feed entry for our channel is not what it claims to be.
    Malformed,
    /// A downloaded package does not match its signed hash or length.
    Package,
    /// The deadline ran out.
    Timeout,
    /// The system clock is earlier than the last time it was used.
    Clock,
    /// UpdateNix failed or did not finish.
    Apply,
    /// Anything else.
    Other,
}

#[derive(Debug)]
pub struct UpdateError {
    pub kind: Kind,
    pub msg: String,
}

impl UpdateError {
    pub fn new(kind: Kind, msg: impl Into<String>) -> UpdateError {
        UpdateError { kind, msg: msg.into() }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for UpdateError {}

impl From<anyhow::Error> for UpdateError {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast::<UpdateError>() {
            Ok(u) => u,
            Err(e) => UpdateError::new(Kind::Other, format!("{e:#}")),
        }
    }
}

pub type Result<T> = std::result::Result<T, UpdateError>;

/// Turn what `tough` reports into a kind and a plain sentence.
pub fn classify(e: &tough::error::Error) -> UpdateError {
    use tough::error::Error as E;
    match e {
        E::ExpiredMetadata { role, .. } => UpdateError::new(
            Kind::Expired,
            format!("the update feed's {role} metadata has expired: the feed is stale or frozen, so it is not trusted (it will be again once it is refreshed)"),
        ),
        E::OlderMetadata { role, current_version, new_version, .. } => behind(&format!("{role} version {new_version}, after having seen {current_version}")),
        E::OlderSnapshotInTimestamp { snapshot_new, snapshot_old, .. } => behind(&format!("snapshot version {snapshot_new}, after having seen {snapshot_old}")),
        E::SnapshotRoleRollback { role, new_role_version, old_role_version, .. } => behind(&format!("{role} version {new_role_version}, after having seen {old_role_version}")),
        E::SnapshotRoleMissing { role, .. } => UpdateError::new(Kind::WrongChannel, format!("this update feed no longer has {role}, which this install has seen in its feed before; it is another channel or an older mirror, ignoring it")),
        E::VerifyMetadata { role, .. } => UpdateError::new(Kind::Signature, format!("the update feed's {role} metadata is not signed by the keys this install trusts; refusing it")),
        E::VerifyRoleMetadata { role, .. } => UpdateError::new(Kind::Signature, format!("the update feed's {role} metadata is not signed by the keys this install trusts; refusing it")),
        E::VerifyTrustedMetadata { .. } => UpdateError::new(Kind::Signature, "the root metadata this install trusts does not verify; refusing to update"),
        E::HashMismatch { .. } | E::MaxSizeExceeded { .. } => UpdateError::new(Kind::Package, "a file from the update feed does not match its signed hash or size; discarded"),
        E::SystemTimeSteppedBackward { .. } => UpdateError::new(Kind::Clock, "this computer's clock reads earlier than the last time this install checked for updates (saved in the current update state generation's latest_known_time.json); not checking until the clock catches up. If the clock was wrong then, remove the directory .*.update next to the AppImage"),
        E::Transport { url, .. } => UpdateError::new(Kind::Unreachable, format!("the update feed could not be read ({url}); it may be down or part-way through publishing, will retry next start")),
        other => UpdateError::new(Kind::Other, format!("the update feed was refused: {other}")),
    }
}

fn behind(what: &str) -> UpdateError {
    UpdateError::new(Kind::Behind, format!("the update feed is older than what this install has already seen ({what}); ignoring it (a stale mirror or a replayed feed)"))
}
