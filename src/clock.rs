//! What time the interface says it is.

use chrono::{DateTime, Utc};

/// Noon on 24 December 2026 UTC, after everything the scenes say has happened.
const SCENE: DateTime<Utc> = DateTime::from_timestamp(1_798_113_600, 0).expect("in range");

/// Now, or always the same moment while a scene is drawn. Everything shown ("5 minutes ago",
/// what has expired) asks here, so that a scene looks the same on any day.
pub fn now() -> DateTime<Utc> {
    if crate::drawing_scene() { SCENE } else { Utc::now() }
}

/// [`now`] in Unix seconds.
pub fn seconds() -> i64 {
    now().timestamp()
}
