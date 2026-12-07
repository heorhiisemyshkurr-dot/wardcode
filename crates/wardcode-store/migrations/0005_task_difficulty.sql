-- Model routing (D-032): the Boss marks each task easy or hard; unknown counts as hard.
ALTER TABLE tasks ADD COLUMN hard INTEGER NOT NULL DEFAULT 1;
