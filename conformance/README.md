# PHP conformance oracle

The PHP oracle installs the exact Composer lock and runs the synthetic inputs in `cases/` against
`barryvdh/laravel-dompdf`. It uses a fresh Laravel application per case. Poppler reads the emitted
PDFs in temporary storage to measure page bounds, text, metadata and resources. The generator
also observes Laravel's HTTP headers and file writes. Only JSON facts are committed. The PDFs,
installed dependencies and temporary application files are deleted after the run.

Use the Docker image and setup pinned in `parity.toml`:

```sh
./scripts/kit parity regenerate
./scripts/kit parity check
```

The kit installs the PHP extensions, Composer and the Poppler command-line readers before invoking
`./conformance/generate.sh`. The output manifest records the runtime, dependency versions and the
case count. Never edit generated JSON by hand. To add an observation, edit the synthetic cases or
the generator, then regenerate twice and check the diff.

The background-image cases compare whether an image was painted and whether
the foreground text survives. Dompdf can precompose a repeating layer into
one raster image, while Rust places individual tiles from a shared XObject.
The Rust geometry tests check tile counts, transforms, clipping, and paint order.
The issue #9 positive fixture repairs the submitted PNG's invalid IDAT checksum.
A Rust regression test also checks that the original bytes report a diagnostic.

Session 2 uses the spec, the JSON inputs and the fixture facts. The PHP oracle is not a source
reference for the Rust implementation. See [the fixture contract](../design/SPEC.md#8-conformance-contract).
