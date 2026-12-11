"""Convert the sample order lines into a TSV of integer totals in cents."""
import csv
import json
from pathlib import Path
import re
import sys


def main(input_path, params_path):
    if json.loads(Path(params_path).read_text(encoding="utf-8")) != {}:
        raise ValueError("this example expects empty parameters")
    with open(input_path, encoding="utf-8-sig", newline="") as source:
        rows = csv.reader(source, strict=True)
        if next(rows, []) != ["item", "units", "unit_price_cents"]:
            raise ValueError("expected columns item,units,unit_price_cents")
        with open("result.tsv", "w", encoding="utf-8", newline="") as output:
            writer = csv.writer(output, delimiter="\t", lineterminator="\n")
            writer.writerow(["item", "total_cents"])
            count = 0
            for item, units, price in rows:
                if not re.fullmatch(r"[A-Za-z0-9_-]+", item):
                    raise ValueError("invalid item identifier")
                if not all(re.fullmatch(r"[0-9]{1,6}", number) for number in (units, price)):
                    raise ValueError("units and unit_price_cents must be one to six digits")
                writer.writerow([item, int(units) * int(price)])
                count += 1
    print(f"Wrote {count} order totals to result.tsv")


if __name__ == "__main__":
    main(*sys.argv[1:])
