# Winter solar yield evidence

Observed daily winter solar yield for the solar yield floor decision
[[winter_yield_floor]].

```sql check=winter-yield-above-floor
SELECT 'missing-solar-data' AS violation,
       CAST(NULL AS VARCHAR) AS day,
       CAST(NULL AS DOUBLE) AS yield_kwh_per_kwp,
       $winter_yield_floor AS floor_kwh_per_kwp
WHERE (SELECT COUNT(*) FROM solar) = 0
UNION ALL
SELECT 'winter-yield-below-floor' AS violation,
       day,
       daily_yield_kwh_per_kwp,
       $winter_yield_floor AS floor_kwh_per_kwp
FROM (
    SELECT substr(CAST(timestamp AS VARCHAR), 1, 10) AS day,
           SUM(CAST(irradiance_w_m2 AS DOUBLE)) / 1000.0 AS daily_yield_kwh_per_kwp
    FROM solar
    GROUP BY 1
)
WHERE daily_yield_kwh_per_kwp < $winter_yield_floor
```
