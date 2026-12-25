//! What the server and the tool daemon share about the isolated desktop.

/// The daemon's name for it. The model knows it as the `desktop` of the `computer` tool.
pub const NAME: &str = "desktop";

/// The sizes it may have, the default first: the picture the model gets is the screen itself, so its coordinates
/// need no conversion.
pub const SIZES: [&str; 4] = ["1280x800", "1024x768", "1280x1024", "1440x900"];
