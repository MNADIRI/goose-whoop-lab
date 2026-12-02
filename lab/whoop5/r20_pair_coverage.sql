-- Run on a consistent copy with sqlite3 -readonly, binding integer Unix seconds
-- :start_ts (inclusive) and :end_ts (exclusive). Expected layout: WHOOP 5.0
-- firmware 50.38.1. LED colour assignments are hypotheses from the capture.
WITH frame AS (
    SELECT ts, record_index,
           MAX(CASE WHEN block = 1 AND source_raw = 3 THEN count ELSE 0 END) AS red_n,
           MAX(CASE WHEN block = 2 AND source_raw = 2 THEN count ELSE 0 END) AS ir_n
    FROM whoop5_r20_slot
    WHERE ts >= :start_ts AND ts < :end_ts
      AND block IN (1, 2) AND slot = 'a' AND detector_raw = 1
      AND drive_raw > 0 AND range_raw > 0 AND count BETWEEN 1 AND 50
      AND length(samples) = 4 * count AND status != 'INVALID'
    GROUP BY ts, record_index
),
per_second AS (
    SELECT ts,
           MAX(red_n > 0) AS has_red, MAX(ir_n > 0) AS has_ir,
           MAX(red_n > 0 AND red_n = ir_n) AS paired
    FROM frame GROUP BY ts
),
paired_runs AS (
    SELECT ts, ts - ROW_NUMBER() OVER (ORDER BY ts) AS run_key
    FROM per_second WHERE paired = 1
),
r18 AS (
    SELECT ts, MAX(sleep_adjacent_raw BETWEEN 70 AND 100) AS candidate_pct,
           MAX(sleep_adjacent_raw > 0) AS active_byte
    FROM whoop5_r18 WHERE ts >= :start_ts AND ts < :end_ts GROUP BY ts
)
SELECT :start_ts AS start_ts, :end_ts AS end_ts,
       (SELECT COUNT(DISTINCT ts) FROM whoop5_r20_slot
         WHERE ts >= :start_ts AND ts < :end_ts) AS r20_seconds_seen,
       (SELECT COUNT(*) FROM per_second WHERE has_red) AS red_seconds,
       (SELECT COUNT(*) FROM per_second WHERE has_ir) AS ir_seconds,
       (SELECT COUNT(*) FROM paired_runs) AS paired_seconds,
       COALESCE((SELECT MAX(n) FROM
         (SELECT COUNT(*) AS n FROM paired_runs GROUP BY run_key)), 0) AS longest_paired_run_s,
       (SELECT COUNT(*) FROM r18 WHERE active_byte) AS r18_attempt_seconds,
       (SELECT COUNT(*) FROM r18 WHERE candidate_pct) AS r18_candidate_pct_seconds,
       (SELECT COUNT(*) FROM paired_runs JOIN r18 USING (ts) WHERE candidate_pct)
         AS paired_seconds_with_r18_candidate;
