-- Where the run's branch was on the remote when the run ended, as Loom read it there: a commit a
-- worker pushed is Loom's to overwrite in a retry, also when no capture brought it (spec P05 R-f).
alter table runs add column remote_tip text;
