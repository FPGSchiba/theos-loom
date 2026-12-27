-- The planning repo's commit whose content an intake judged. An epic edited while it is in `intake`
-- is judged again without a move of its own, so its last move names an older commit; what changed
-- since the intake is counted from this one (spec P05 R-o, R-q). A verdict from before has none.
alter table intake_verdicts add column commit_sha text;
