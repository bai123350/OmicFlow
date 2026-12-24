# No package installation needed. Keep the wire reader out of the user's scope.
local({
    options(warn = 1L)
    source <- file("stdin", "r")
    scope <- new.env(parent = globalenv())
    hex <- function(data) paste(sprintf("%02x", as.integer(data)), collapse = "")
    text <- function(value) hex(charToRaw(enc2utf8(value)))
    repeat {
        line <- readLines(source, n = 1L, warn = FALSE)
        if (!length(line)) break
        at <- seq.int(1L, nchar(line), by = 2L)
        code <- rawToChar(as.raw(strtoi(substring(line, at, at + 1L), 16L)))
        Encoding(code) <- "UTF-8"
        plotfile <- tempfile(fileext = ".png")
        logfile <- tempfile()
        con <- file(logfile, open = "wt", encoding = "UTF-8")
        sink(con)
        sink(con, type = "message")
        status <- "ok"
        device <- NULL
        if (capabilities("png")) tryCatch({
            png(plotfile, width = 840L, height = 520L)
            device <- dev.cur()
        }, error = function(e) cat("PNG: ", conditionMessage(e), "\n", sep = ""))
        setTimeLimit(elapsed = 60)
        tryCatch({
            for (expr in parse(text = code, keep.source = FALSE)) {
                result <- withVisible(eval(expr, envir = scope))
                if (result$visible) print(result$value)
            }
        }, error = function(e) {
            status <<- "error"
            cat("Error: ", conditionMessage(e), "\n", sep = "")
        })
        setTimeLimit(cpu = Inf, elapsed = Inf)
        if (length(device) && device %in% dev.list()) dev.off(device)
        sink(type = "message")
        sink()
        close(con)
        log <- readBin(logfile, "raw", 32769L)
        output <- iconv(rawToChar(log), "UTF-8", "UTF-8", sub = "?")
        if (nchar(output) > 8192L) output <- paste0(substr(output, 1L, 8192L), "\n[truncated]")
        image <- raw()
        if (file.exists(plotfile)) {
            image <- readBin(plotfile, "raw", 524289L)
            if (length(image) > 524288L) {
                output <- paste0(output, "\n[plot exceeds 512 KiB]")
                image <- raw()
            }
        }
        unlink(c(logfile, plotfile))
        variables <- vapply(head(ls(scope), 64L), function(key) {
            value <- get(key, envir = scope)
            size <- if (is.null(dim(value))) length(value) else paste(dim(value), collapse = "×")
            peek <- if (is.atomic(value) && length(value) <= 6) {
                substr(paste(value, collapse = ", "), 1L, 96L)
            } else ""
            paste(substr(key, 1L, 64L), "·", typeof(value), paste0("[", size, "]"), peek)
        }, character(1L))
        cat("NB1", status, text(output), text(paste(variables, collapse = "\n")), hex(image),
            sep = "\t")
        cat("\n")
        flush(stdout())
    }
})
