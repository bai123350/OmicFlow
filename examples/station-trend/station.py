"""Compare two yearly means with all sites or only sites measured in both years."""
import csv
import json
import sys
from collections import defaultdict
from pathlib import Path
from statistics import fmean


def main(input_file, params_file):
    observations = defaultdict(lambda: defaultdict(list))
    with Path(input_file).open(encoding="utf-8", newline="") as source:
        for row in csv.DictReader(source):
            observations[int(row["year"])][row["station"]].append(float(row["measurement"]))
    if len(observations) != 2:
        raise ValueError("This comparison requires exactly two years.")
    first, last = sorted(observations)
    subset = json.loads(Path(params_file).read_text(encoding="utf-8"))["subset"]
    shared = observations[first].keys() & observations[last].keys()
    if subset not in ("all", "paired") or (subset == "paired" and not shared):
        raise ValueError("Choose all sites or an available set of paired sites.")

    means = []
    with open("yearly_means.csv", "w", encoding="utf-8", newline="") as output:
        rows = csv.writer(output)
        rows.writerow(["year", "stations", "mean"])
        for year in (first, last):
            sites = sorted(shared if subset == "paired" else observations[year])
            # Each station has the same weight, even if it reported more readings.
            mean = fmean(fmean(observations[year][site]) for site in sites)
            means.append(mean)
            rows.writerow([year, len(sites), mean])
    with open("metrics.csv", "w", encoding="utf-8", newline="") as output:
        rows = csv.writer(output)
        rows.writerow(["baseline_mean", "current_mean", "change"])
        rows.writerow([*means, means[1] - means[0]])
    print(f"{subset} stations: {first} to {last}, change = {means[1] - means[0]:g}")


if __name__ == "__main__":
    main(*sys.argv[1:])
