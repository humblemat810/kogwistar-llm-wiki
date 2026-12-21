# LLM-Wiki 0.7.6

## Release Status

- Release tag: `v0.7.6`
- Version: `0.7.6`
- Release type: patch
- Kogwistar floor: `0.8.8`
- KG Doc Parser range: `0.2.28` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Query Facade And Dependency Alignment

Complete the merged Gremlin and GraphQL query-facade work and align release
metadata with the tested upstream versions.

### Changes since 0.7.5

- Add the Rust GraphQL schema adapter and bounded Gremlin translator with
  parity coverage for directed endpoint incidence reads (SQ-07/SQ-08).
- Add an authenticated scoped graph read adapter for the query facades.
- Add Rust endpoint-incidence documentation and native/Rust parity tests.
- Update the tested Kogwistar floor to `0.8.8` and parser floor to `0.2.28`.
- Update workflow parser and Kogwistar source pins used by CI and container
  publication.
- Apply Rust formatting and remove stale imports to satisfy CI gates.
- Add the package-level `__version__` marker.
- Refresh top-level repository documentation for dual-language execution,
  query facades, and agent surfaces.
