//! What the server and the tool daemon share about the `browser` tool.

/// The daemon's name for it, and the model's.
pub const NAME: &str = "browser";

/// The keys the model may press.
pub const KEYS: [&str; 14] = [
    "Enter",
    "Tab",
    "Escape",
    "Backspace",
    "Delete",
    "Space",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "PageUp",
    "PageDown",
    "Home",
    "End",
];
