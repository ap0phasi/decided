# Pilot chart evidence

The pilot contact-time chart plots pilot inactivation results against contact
time. It informed the contact-time decision.

```artifact name=pilot-chart
command = python analysis/pilot_chart.py --out evidence/pilot_chart.png
sources = analysis/pilot_chart.py, evidence/imu.csv
```
