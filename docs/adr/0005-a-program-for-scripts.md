# The scripts of a vault run in their own process

`rnote-engine script` runs the scripts and the canvas blocks of one vault, so no script runs in the app or in the engine.
It is the engine's own file in a second role, so there is nothing more to install and both parts always match.
The engine starts one per vault on demand, and each window of the app connects to it on a local socket.

- A script that crashes or fills its memory stops only that process.
  The engine starts it again, and after 3 crashes in 5 minutes only the user can.
- The windows of a vault share one load of the scripts, so a slot and an open connection exist once.
  A call names its window, and the answer and the UI commands go to that window.
- The app asks the user which code may run and writes the answer to a file.
  The script program reads that file before it loads the scripts of the vault, and it never writes to it.
- The app still checks each canvas block, because it knows which edits the user typed.
- An agent cannot ask the engine for the script program.

## Considered options

- **Run the scripts in the engine.**
  Rejected because one bad script could stop the process that owns the notes.
- **Keep them in the app.**
  Rejected because a script then runs once per window and only while a window is open, so it cannot answer for an agent.
- **A binary of its own, `rnote-script`.**
  Rejected because it is one more thing to install and update, and it gives no more safety.
- **Send all calls through the engine.**
  Rejected because each frame of a moving plot would pass two sockets.

## Consequences

- The file of the engine has the JavaScript engine in it, which the engine itself never runs.
- A call of a script costs one trip over a socket.
- A vault that is open in the app has a script program also with no scripts, because it watches for new ones.
