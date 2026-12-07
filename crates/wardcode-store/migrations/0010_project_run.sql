-- D-085: the command that starts the program, so acceptance can start it.
ALTER TABLE projects ADD COLUMN run_command TEXT;
