# Fails when a prose line in the given Markdown files is wider than 80 columns.
# Code blocks, tables, headings and front matter are exempt. Wrap the whole
# paragraph again when an edit makes a line too long.
FNR == 1 { fence = 0; front = ($0 == "---") ; if (front) next }
front { if ($0 == "---") front = 0; next }
/^[[:space:]]*```/ { fence = !fence; next }
fence || /^[[:space:]]*\|/ || /^#/ { next }
length > 80 {
    printf "%s:%d: %d columns; wrap the paragraph at 80\n", FILENAME, FNR, length
    failed = 1
}
END { exit failed }
