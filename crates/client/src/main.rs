//! `hills` client binary.
//!
//! The client never runs game rules itself. It sends commands to a server
//! (embedded or remote), receives snapshots, and renders an interpolated
//! view of them. It may read `hills-sim` for shared constants and terrain
//! queries (height/slope lookups for rendering and picking).

fn main() {
    println!(
        "hills client (protocol v{}) — not implemented yet",
        hills_proto::PROTOCOL_VERSION
    );
}
