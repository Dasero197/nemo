ALTER TABLE materials ADD COLUMN sensitive INTEGER NOT NULL DEFAULT 0 CHECK (sensitive IN (0, 1));
ALTER TABLE materials ADD COLUMN original_removed INTEGER NOT NULL DEFAULT 0 CHECK (original_removed IN (0, 1));
