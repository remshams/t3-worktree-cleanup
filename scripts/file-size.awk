# Fails when a given Rust file is too long: 800 lines of production code, 1,500
# in a test file. The limits only stop the longest files; they aren't a size to
# aim for. An inline `#[cfg(test)] mod name { ... }` doesn't count. rustfmt puts
# its closing brace in the first column.
function report(    is_test, limit, fix) {
    is_test = path ~ /(^|\/)(tests|test_support)\/|(^|[\/_])(tests|test_support)\.rs$/
    limit = is_test ? 1500 : 800
    if (lines <= limit) return
    fix = is_test \
        ? "If it covers several features, split it by feature. If it covers only one, don't split it: raise the limit for test files in scripts/file-size.awk." \
        : "Split it by feature or responsibility. Don't move lines into a file such as helpers2 to get below the limit."
    printf "%s has %d lines, %d are allowed. %s\n", path, lines, limit, fix
    failed = 1
}
FNR == 1 { report(); path = FILENAME; lines = start = inside = 0 }
{ lines++ }
inside { if (/^}$/) { lines = start - 1; start = inside = 0 }; next }
/^#\[cfg\(test\)\]$/ { start = lines }
# Attributes between `#[cfg(test)]` and `mod`, which rustfmt may wrap.
/^(#\[| |\)\]$)/ { next }
start && /^(pub(\([^)]*\))? )?mod [[:alnum:]_]+ [{]$/ { inside = 1; next }
{ start = 0 }
END { report(); exit failed }
