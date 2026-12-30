CREATE VIEW imu AS SELECT * FROM read_csv_auto('evidence/imu.csv');
CREATE VIEW pilot_runs AS SELECT CAST(NULL AS DOUBLE) AS contact_min, CAST(NULL AS DOUBLE) AS log_inactivation WHERE FALSE;
