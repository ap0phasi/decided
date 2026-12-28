-- Empty pilot results before the expected 2027-03-15 date: ready is WAITING.
CREATE VIEW pilot_runs AS
SELECT CAST(NULL AS DOUBLE) AS contact_min,
       CAST(NULL AS DOUBLE) AS log_inactivation
WHERE FALSE;
