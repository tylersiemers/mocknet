-- Only used in IP mode, where every device has one.
ALTER TABLE devices ADD COLUMN address TEXT;
CREATE UNIQUE INDEX devices_address ON devices (address);

CREATE TABLE fault_policies (
    name   TEXT PRIMARY KEY,
    -- The whole policy as JSON.
    policy TEXT NOT NULL
) STRICT;
