# Site solar yield

Open decision: determine the site solar yield from pilot irradiance data,
expected 2027-04-01. The assumed value is used provisionally until then.

```sql ready=site-solar-yield
SELECT COUNT(*) AS samples, AVG(CAST(irradiance_w_m2 AS DOUBLE)) AS mean_irradiance_w_m2
FROM pilot_irradiance
HAVING COUNT(*) > 0
```
