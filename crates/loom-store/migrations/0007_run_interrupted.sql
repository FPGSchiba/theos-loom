-- A run whose work was lost in a restart (its clone went with it) is marked, not rewritten: its
-- stop cause and verdict stay as they were (T6, run records are facts). The facts read a run with
-- `interrupted_at` as interrupted, which uses no retry (spec P05 R-e).
alter table runs add column interrupted_at timestamptz;

-- `slicing_verdicts.merge_commits` holds every commit of the merge, head first; the single
-- `merge_commit` column of 0005 is not needed any more.
alter table slicing_verdicts drop column merge_commit;
