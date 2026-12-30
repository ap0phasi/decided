# IMU sample rate

The IMU samples at 1 kHz.

```sql check=rate-holds
SELECT 1 FROM imu WHERE dt_us NOT BETWEEN 990 AND 1010 LIMIT 1
```
