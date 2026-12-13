# AGPLv3 license so rnote can use MuPDF

rnote is licensed AGPLv3 and not MIT, because the PDF engine with the best memory use and first-page speed, MuPDF, is AGPL.
We measured MuPDF 1.27.2 against pdfium 161.0.8206.0 on an M4 Pro on 2026-12-12.
MuPDF used about 2.5 times less memory (20 to 25 MB against 45 to 60 MB), showed the first page up to 2.7 times faster on 2 of 3 files and got text with letter boxes up to 1.7 times faster on all 3 files.
pdfium rendered all pages up to 1.4 times faster on 2 of 3 files.
pdfium is not thread-safe, so parallel render needs one process per worker, while MuPDF renders in parallel in one process.
The memory target for the whole app is under 100 MB, so pdfium alone would use about half of it.

## Considered options

- MIT with pdfium in a helper process that runs only while a PDF is open.
  Rejected because of the higher memory use and the slower first page.

## Consequences

- Nobody can put rnote code into a closed-source app.
- Every Rust extension that builds into rnote must use a license that fits AGPLv3.
- rnote can also use GPL code from Zed, such as its `rope` and `sum_tree` crates, where they help speed.
- A later license change needs every contributor to agree, so this choice is cheap only before outside contributions.
