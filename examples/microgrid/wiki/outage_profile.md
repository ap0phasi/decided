# Outage profile

Observed outage durations for the maximum expected outage decision
[[max_expected_outage_hours]].

```sql check=outage-within-decision
SELECT 'missing-outage-data' AS violation,
       CAST(NULL AS VARCHAR) AS event_id,
       CAST(NULL AS VARCHAR) AS start_timestamp,
       CAST(NULL AS DOUBLE) AS duration_hours,
       $max_expected_outage_hours AS limit_hours
WHERE (SELECT COUNT(*) FROM outages) = 0
UNION ALL
SELECT 'outage-exceeds-decision' AS violation,
       CAST(event_id AS VARCHAR) AS event_id,
       CAST(start_timestamp AS VARCHAR) AS start_timestamp,
       CAST(duration_hours AS DOUBLE) AS duration_hours,
       $max_expected_outage_hours AS limit_hours
FROM outages
WHERE CAST(duration_hours AS DOUBLE) > $max_expected_outage_hours
```
