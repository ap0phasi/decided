# IMU cutoff

I'd rather accept some noise than add lag, so {{imu_cutoff}}.
Rests on ![[imu_sample_rate]]. Related: [[overload_drop_oldest]].

```sql check=below-nyquist
SELECT $imu_cutoff AS cutoff WHERE $imu_cutoff >= 500
```

```sql check=noise-tolerable
SELECT quantile_cont(noise_rms, 0.99) AS p99 FROM imu
WHERE ts > $as_of::TIMESTAMP - INTERVAL 30 DAY
HAVING count(*) = 0 OR p99 >= 0.05
```
