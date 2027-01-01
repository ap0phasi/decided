-- External read-only DuckDB views available to wiki SQL check and ready blocks.
--
-- The sample IMU evidence uses far-future timestamps so the SPEC rolling-window
-- checks in wiki/imu_sample_rate.md and wiki/imu_cutoff.md stay deterministic
-- for local draft/release smoke runs.
--
-- The pilot_runs view is intentionally empty before the expected 2027-03-15
-- pilot results, so the contact_time ready query reports WAITING.

CREATE VIEW imu AS
SELECT * FROM read_csv_auto('evidence/imu.csv');

CREATE VIEW pilot_runs AS
SELECT CAST(NULL AS DOUBLE) AS contact_min,
       CAST(NULL AS DOUBLE) AS log_inactivation
WHERE FALSE;
