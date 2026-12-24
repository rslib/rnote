# The scripts of a vault run in their own program

`rnote-script` runs the scripts and the canvas blocks of one vault, so the app and the engine have no JavaScript engine in them.
The engine starts one per vault on demand, and each window of the app connects to it on a local socket.

- A script that crashes or fills its memory stops only `rnote-script`.
  The engine starts it again, and after 3 crashes in 5 minutes only the user can.
- The windows of a vault share one load of the scripts, so a slot and an open connection exist once.
  A call names its window, and the answer and the UI commands go to that window.
- The app asks the user which code may run and writes the answer to a file.
  `rnote-script` reads that file before it loads the scripts of the vault, and it never writes to it.
- The app still checks each canvas block, because it knows which edits the user typed.
- An agent cannot ask the engine for `rnote-script`.

## Considered options

- **Run the scripts in the engine.**
  Rejected because one bad script could stop the process that owns the notes, and the engine would carry a JavaScript engine for users with no scripts.
- **Keep them in the app.**
  Rejected because a script then runs once per window and only while a window is open, so it cannot answer for an agent.
- **Send all calls through the engine.**
  Rejected because each frame of a moving plot would pass two sockets.

## Consequences

- The install has one more binary, which must be next to `rnote-engine` or on `PATH`.
- A call of a script costs one trip over a socket.
- A vault that is open in the app has one `rnote-script` also with no scripts, because it watches for new ones.
