# Site load profile

Observed hourly site load evidence for the peak-load and nightly-energy
decisions [[peak_load_kw]] and [[nightly_load_kwh]].

```sql check=peak-demand-within-decision
SELECT 'missing-load-peak-data' AS violation,
       CAST(NULL AS VARCHAR) AS observed_at,
       CAST(NULL AS DOUBLE) AS observed_kw,
       $peak_load_kw AS limit_kw
WHERE (SELECT COUNT(*) FROM loads) = 0
UNION ALL
SELECT 'peak-demand-exceeds-decision' AS violation,
       CAST(timestamp AS VARCHAR) AS observed_at,
       CAST(load_kw AS DOUBLE) AS observed_kw,
       $peak_load_kw AS limit_kw
FROM loads
WHERE CAST(load_kw AS DOUBLE) > $peak_load_kw
```

```sql check=nightly-energy-within-decision
SELECT 'missing-nightly-load-data' AS violation,
       CAST(NULL AS VARCHAR) AS day,
       CAST(NULL AS DOUBLE) AS nightly_kwh,
       $nightly_load_kwh AS limit_kwh
WHERE (
    SELECT COUNT(*) FROM loads
    WHERE CAST(substr(CAST(timestamp AS VARCHAR), 12, 2) AS INTEGER) < 6
) = 0
UNION ALL
SELECT 'nightly-energy-exceeds-decision' AS violation,
       day,
       nightly_kwh,
       $nightly_load_kwh AS limit_kwh
FROM (
    SELECT substr(CAST(timestamp AS VARCHAR), 1, 10) AS day,
           SUM(CAST(load_kw AS DOUBLE)) AS nightly_kwh
    FROM loads
    WHERE CAST(substr(CAST(timestamp AS VARCHAR), 12, 2) AS INTEGER) < 6
    GROUP BY 1
)
WHERE nightly_kwh > $nightly_load_kwh
```
