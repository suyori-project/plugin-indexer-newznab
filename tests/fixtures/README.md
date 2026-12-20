# Newznab responses

These XML files are responses captured from [Prowlarr](https://github.com/Prowlarr/Prowlarr) 3.1.0.5799 on an isolated network. Its Generic Newznab indexer used a controlled local feed with a synthetic release.

- `newznab-caps.xml` came from `/2/api?t=caps`.
- `newznab-tvsearch.xml` came from `/2/api?t=tvsearch&tvdbid=1234&season=1&ep=5&limit=10&offset=0`.

The service host was replaced with a reserved example host, the API key with `REDACTED`, and the encoded download link with `opaque`. The test server substitutes its own loopback origin and temporary credential. The [Newznab Web API examples](https://newznab.readthedocs.io/en/latest/misc/api.html) illustrate the legacy RSS format used for the separate GUID regression cases in `wire.py`. Pagination, alternate capabilities, errors and redirects are constructed by the test harness.
