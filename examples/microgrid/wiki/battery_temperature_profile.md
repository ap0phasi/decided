# Battery temperature profile

Observed battery temperatures checked against the 0 to 45 degrees Celsius
charging range for the LFP chemistry decision [[battery_chemistry]].

```sql check=charging-temperature-within-range
SELECT 'missing-battery-temperature-data' AS violation,
       CAST(NULL AS VARCHAR) AS observed_at,
       CAST(NULL AS DOUBLE) AS temperature_c
WHERE (SELECT COUNT(*) FROM battery_temperatures) = 0
UNION ALL
SELECT 'battery-temperature-outside-charging-range' AS violation,
       CAST(timestamp AS VARCHAR) AS observed_at,
       CAST(temperature_c AS DOUBLE) AS temperature_c
FROM battery_temperatures
WHERE CAST(temperature_c AS DOUBLE) < 0.0
   OR CAST(temperature_c AS DOUBLE) > 45.0
```
