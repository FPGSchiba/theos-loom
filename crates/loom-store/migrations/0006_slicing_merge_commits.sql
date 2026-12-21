-- A slicing pull request can leave more than one commit that the poller must not take as a change
-- by Jann: its merge commit and its head commit (spec P05 R-q, Ruling 11). `merge_commit` stays
-- the first commit recorded; `merge_commits` holds all of them.
alter table slicing_verdicts add column merge_commits text[] not null default '{}';
update slicing_verdicts set merge_commits = array[merge_commit] where merge_commit is not null;
