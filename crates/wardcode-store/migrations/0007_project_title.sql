-- A short name the Boss gives the project with its first plan (D-058); '' until then.
ALTER TABLE projects ADD COLUMN title TEXT NOT NULL DEFAULT '';
