# Critical load audit

Open decision: audit the actual critical load against the assumed
![[critical_load_kw]] value. Expected 2027-02-01.

```sql ready=critical-load-audit
SELECT COUNT(*) AS samples, AVG(CAST(critical_load_kw AS DOUBLE)) AS mean_critical_load_kw
FROM critical_load_audit
HAVING COUNT(*) > 0
```
