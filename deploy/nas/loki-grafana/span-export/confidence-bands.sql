-- Radiobox wake-confidence band analysis over the span archive (DuckDB).
--
-- The archive is date-partitioned NDJSON written by export-spans.sh:
--   <share>/spans/date=YYYY-MM-DD/spans.ndjson
-- Each line is a radiobox.span/v1 record; wake measurements are under `attrs`.
-- Point :archive at your NAS share mount, e.g.
--   /Volumes/radiobox-logs/spans  (macOS SMB)  or  /mnt/radiobox-logs/spans.
--
-- Run:  duckdb -c ".read confidence-bands.sql"
--   (or set the path inline:  SET VARIABLE archive = '/mnt/.../spans';)

-- read_json_auto with a glob + hive partitioning gives us `date` as a column
-- for free, and typed access to nested attrs.* fields.
CREATE OR REPLACE VIEW spans AS
SELECT *
FROM read_json_auto(
  getenv('RADIOBOX_SPANS') || '/date=*/spans.ndjson',
  hive_partitioning = true,
  union_by_name = true,
  ignore_errors = true
);

-- Wake events only (the wakeword service emits stage='wake.capture' with
-- attrs.wake_confidence). attrs is a nested struct, so attrs.wake_confidence
-- reads as a typed DOUBLE — no regex, no LogQL.
CREATE OR REPLACE VIEW wake_events AS
SELECT
  ts::TIMESTAMP                        AS ts,
  turn_id,
  component,
  stage,
  ok,
  attrs.wake_model                     AS wake_model,
  attrs.wake_confidence::DOUBLE        AS wake_confidence
FROM spans
WHERE stage = 'wake.capture'
  AND attrs.wake_confidence IS NOT NULL;

-- Confidence-band breakdown: how many detections fall in each 0.05 band, and
-- how many cleared the production gate (0.72, see commit 8c91aa4). This is the
-- recurring false-wake analysis — trivial group-by in SQL, clunky in LogQL.
SELECT
  printf('%.2f–%.2f', band * 0.05, band * 0.05 + 0.05) AS confidence_band,
  count(*)                                             AS detections,
  count(*) FILTER (WHERE wake_confidence >= 0.72)      AS above_gate,
  round(100.0 * count(*) FILTER (WHERE wake_confidence >= 0.72) / count(*), 1) AS pct_above_gate
FROM (
  SELECT wake_confidence, floor(wake_confidence / 0.05)::INT AS band
  FROM wake_events
  WHERE ts >= now() - INTERVAL 30 DAY
)
GROUP BY band
ORDER BY band;
