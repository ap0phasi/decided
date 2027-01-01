# IMU sample rate

The IMU samples at 1 kHz. See [the datasheet](evidence/imu.pdf).

```sql check=rate-holds
SELECT median(dt_us) FROM imu
WHERE ts > $as_of::TIMESTAMP - INTERVAL 7 DAY
HAVING count(*) = 0 OR median(dt_us) NOT BETWEEN 990 AND 1010
```
