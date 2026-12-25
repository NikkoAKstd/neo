-- Per-profile settings document (the app's `/api/config`): arbitrary JSON the app reads, edits and
-- writes back. The model of a profile is NOT kept here (it comes from the profile registry).
CREATE TABLE profile_settings (
    profile    TEXT PRIMARY KEY NOT NULL,
    doc        TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
