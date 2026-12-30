# Contact time

Not decided. Needs inactivation results from the pilot study, expected
2027-03-15.

```sql ready=pilot-results
SELECT contact_min, min(log_inactivation) AS worst_case
FROM pilot_runs
GROUP BY contact_min
```
