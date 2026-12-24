-- The version of a built-in profile that `yaml` started from. The difference is
-- what the user changed. NULL for the user's own profiles.
ALTER TABLE profiles ADD COLUMN base TEXT;

-- Built-in profiles that the user deleted, so that updates do not add them again.
CREATE TABLE deleted_profiles (
    name TEXT PRIMARY KEY
) STRICT;

-- 0 in databases from before the column `base`. The server then finds out which
-- profiles are built-in ones, see `built_in.rs`.
ALTER TABLE fleet ADD COLUMN bases_known INTEGER NOT NULL DEFAULT 0;
