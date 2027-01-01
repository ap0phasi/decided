#!/usr/bin/env python3
"""Render the pilot contact-time chart (reference script, never run by checks)."""

import argparse


def main() -> None:
    parser = argparse.ArgumentParser(description="Render the pilot contact-time chart.")
    parser.add_argument("--out", default="evidence/pilot_chart.png")
    args = parser.parse_args()
    print(f"would write {args.out}")


if __name__ == "__main__":
    main()
