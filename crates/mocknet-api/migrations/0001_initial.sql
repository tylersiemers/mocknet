CREATE TABLE profiles (
    name TEXT PRIMARY KEY,
    yaml TEXT NOT NULL
) STRICT;

CREATE TABLE devices (
    id          INTEGER PRIMARY KEY,
    hostname    TEXT    NOT NULL UNIQUE,
    port        INTEGER NOT NULL UNIQUE,
    profile     TEXT    NOT NULL REFERENCES profiles (name),
    enabled     INTEGER NOT NULL,
    -- The rest is JSON. It is only read at startup, never searched.
    credentials TEXT    NOT NULL,
    tags        TEXT    NOT NULL,
    variables   TEXT    NOT NULL,
    commands    TEXT    NOT NULL
) STRICT;

-- One row, added once the database has its first contents.
CREATE TABLE fleet (
    only_row       INTEGER PRIMARY KEY CHECK (only_row = 1),
    next_device_id INTEGER NOT NULL
) STRICT;
