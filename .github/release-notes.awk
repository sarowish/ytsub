# Prints the release notes for one version from CHANGELOG.md:
#
#   awk -v version=0.12.0 -f .github/release-notes.awk CHANGELOG.md
#
# GitHub shows every line break in release notes, so entries and paragraphs that
# span several lines are printed as one. Only lists that use `-` are supported.
# Code blocks and other lists would be joined into one line. Fails if the
# version has no entries.

/^## / {
    in_section = index($0, "## [" version "]") == 1
    next
}

!in_section { next }

/^#/ || /^$/ {
    end_line()
    print
    next
}

# An entry, nested or not, starts a new line of output.
/^ *- / {
    end_line()
    line = $0
    has_entries = 1
    next
}

# Anything else continues the line before it.
{
    sub(/^ +/, "")
    line = line == "" ? $0 : line " " $0
}

END {
    end_line()
    if (!has_entries) {
        print "::error::CHANGELOG.md has no entries for version " version > "/dev/stderr"
        exit 1
    }
}

function end_line() {
    if (line != "") print line
    line = ""
}
