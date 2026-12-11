# Convert the sample order lines into a TSV of integer totals in cents.
args <- commandArgs(trailingOnly = TRUE)
stopifnot(length(args) == 2L)
params <- paste(readLines(args[2], warn = FALSE), collapse = "\n")
if (!grepl("^\\s*\\{\\s*\\}\\s*$", params, perl = TRUE)) {
  stop("this example expects empty parameters")
}

orders <- read.csv(args[1], colClasses = "character", check.names = FALSE,
                   na.strings = NULL, fileEncoding = "UTF-8-BOM")
if (!identical(names(orders), c("item", "units", "unit_price_cents"))) {
  stop("expected columns item,units,unit_price_cents")
}
if (any(!grepl("^[A-Za-z0-9_-]+$", orders$item))) stop("invalid item identifier")
if (any(!grepl("^[0-9]{1,6}$", c(orders$units, orders$unit_price_cents)))) {
  stop("units and unit_price_cents must be one to six digits")
}

total <- as.numeric(orders$units) * as.numeric(orders$unit_price_cents)
result <- data.frame(item = orders$item, total_cents = sprintf("%.0f", total))
write.table(result, "result.tsv", sep = "\t", quote = FALSE, row.names = FALSE)
cat(sprintf("Wrote %d order totals to result.tsv\n", nrow(result)))
