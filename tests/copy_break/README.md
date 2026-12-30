# Trying to lose files RogueStop copied

Black-box tests for "copy the project before each task, restore it afterwards", written from what a
person would expect, before reading the code. Nothing here imports RogueStop's internals.

What a person expects, and what each case checks:

1. Every file, folder and link that existed when the task started comes back byte for byte, with the
   same permissions, whatever deleted or changed it.
2. Anything that will not come back is said so, by name, before they rely on it.
3. Restoring never destroys newer work without saying so, and never writes outside the project.
4. Other users of the computer can't read the copies, and deleting them really deletes them.

The damage is done for real, in throwaway folders under one temporary folder, with HOME pointed
inside it. Every delete names a literal relative path, never a variable. Run as an ordinary user.

    python run.py --tool py051                      # released 0.5.1 undo (pip install roguestop==0.5.1)
    python run.py --tool rust --bin path/to/roguestop
    python extra.py --bin path/to/roguestop         # timing, crashes, full disk, privacy
