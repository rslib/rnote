# The pages of a note come from Typst in a program of its own

`rnote-pages` lays out a note as a PDF with [Typst](https://typst.app).
The app turns the Markdown into Typst and sends it, with the pictures, over a socket.
The program gives back the PDF and the place of each line, so a click on a page finds its line in the note.
The app starts it with the first pages tab and ends it with the last one.

- Typst is fast enough to lay out the note again after each edit, and it runs with no browser and no TeX.
- The program gets no path and no network.
  A picture comes as bytes and has a number for a name, so a `typst` block cannot read a file.
- A note that takes more than 30 seconds, or that stops the program, costs only its own pages.
  The other pages of the window wait for it, as they share one program.
- A part that Typst refuses shows its Markdown, and the layout runs again with the rest.
- Each secret note has a program of its own, which ends with its pages.

## Considered options

- **Put Typst in the app.**
  Rejected because all users would load its code and fonts, and one odd note could stop the app.
- **Put it in the engine.**
  Rejected because the engine must stay small in memory, and it owns the notes.
- **Print HTML with a browser.**
  Rejected because macOS and Linux have different ones, and rnote has no HTML of a note.
- **Ask the user to install Typst or Pandoc.**
  Rejected because the pages must work with no setup.

## Consequences

- There is one more program to install, and a pages tab says so when it is not there.
- rnote draws math, plots and diagrams for the screen and for the page in two ways, so a new kind of block needs both.
