CREATE TABLE trial (
    id TEXT PRIMARY KEY,
    snapshot TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    offset_s INTEGER,
    ended_ms INTEGER,
    end_offset_s INTEGER,
    duration_ns INTEGER,
    committed INTEGER NOT NULL DEFAULT 0,
    left_count INTEGER NOT NULL DEFAULT 0,
    right_count INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'incomplete',
    reason TEXT,
    CHECK (state IN ('incomplete', 'completed'))
) STRICT;

CREATE TABLE observation (
    trial_id TEXT NOT NULL REFERENCES trial(id),
    record_no INTEGER PRIMARY KEY,
    side TEXT NOT NULL CHECK (side IN ('L', 'R')),
    side_no INTEGER NOT NULL CHECK (side_no > 0),
    rx_ns INTEGER NOT NULL CHECK (rx_ns >= 0),
    host_unix_ms INTEGER NOT NULL,
    frame_in_chunk INTEGER NOT NULL,
    device_tick INTEGER,
    device_seq INTEGER,
    p1_v REAL NOT NULL, p2_v REAL NOT NULL, p3_v REAL NOT NULL,
    p4_v REAL NOT NULL, p5_v REAL NOT NULL, p6_v REAL NOT NULL,
    ax_g REAL NOT NULL, ay_g REAL NOT NULL, az_g REAL NOT NULL,
    gx_dps REAL NOT NULL, gy_dps REAL NOT NULL, gz_dps REAL NOT NULL,
    battery_v REAL NOT NULL,
    raw BLOB NOT NULL,
    UNIQUE (side, side_no)
) STRICT;
CREATE INDEX by_time ON observation(rx_ns, record_no);
CREATE INDEX by_side ON observation(side, rx_ns, record_no);
PRAGMA user_version = 2;
