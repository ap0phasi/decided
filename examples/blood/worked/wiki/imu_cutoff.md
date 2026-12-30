# IMU cutoff

I'd rather accept some noise than add lag, so {{imu_cutoff}}.
Rests on ![[imu_sample_rate]]. Related: [[overload_drop_oldest]].

```sql check=below-nyquist
SELECT 1 WHERE $imu_cutoff >= 500
```

```sql check=noise-tolerable
SELECT 1 FROM imu WHERE noise_rms > 0.05 LIMIT 1
```
