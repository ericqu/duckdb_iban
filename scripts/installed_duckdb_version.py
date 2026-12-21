"""Print the version an extension must be stamped with to load in the installed DuckDB.

Development builds (`vX.Y.Z-devN`) check the source commit, other builds their version name.
Used by the `next` job in .github/workflows/CI.yml.
"""

import duckdb

version, commit = duckdb.connect().execute("SELECT library_version, source_id FROM pragma_version()").fetchall()[0]
print(commit if "-dev" in version else version)
