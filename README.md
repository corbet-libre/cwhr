# cwhr

"Where is the human?" for **one physical machine**: layer 3 of the desk suite (cddc, ckvm, cwhr, cdsk). It turns two facts
this machine can see into one presence state and one dumb action. Event-based (no interval; the only timer is a bounded
one-shot retry when clck could not be reached), nothing leaves the machine, safe Rust.

| fact | from |
|---|---|
| the shared display's verdict `here` / `elsewhere` / `unknown` | ckvm's desk socket (`ckvm::desk`), served by the sensor machine and read through the shared home |
| a Sunshine stream is attached | Sunshine itself: `global_prep_cmd = [{ do = "cwhr stream on", undo = "cwhr stream off" }]` |

| presence | when |
|---|---|
| `remote` | a stream is attached (a stream = present) |
| `away` | the display is `elsewhere` and no stream is attached |
| `here` | anything else, **including every unknown**: no sensor, a lost connection, a device missing from the snapshot |

Fail-safe = present: nothing unknown ever produces `away`. The human's **pin** (`cwhr pin here|remote|away|auto`) always wins
and is published in `cwhr state`; it ends only by `auto`.

The one action: **`away` shows the kiosk, everything else hides it**, as a command to clck's lock-less kiosk daemon
(`clck kiosk on|off` over its control socket). cwhr knows nothing else of clck, and clck knows nothing of presence. The
desired state is sent at start, on every change, on every desk (re)connect (so a restarted kiosk daemon is told again) and
retried a bounded number of times when clck does not answer.

```console
$ cwhr daemon [--desk-socket PATH] [--clck-control PATH] [--device dell-u4323qe]
$ cwhr state            # {"ok":true,"presence":"away","reason":"...","kiosk":true,"delivered":true,"stream":false,...}
$ cwhr stream on|off    # Sunshine's do/undo: NEVER fails (Sunshine drops a stream whose do-command fails); a daemon that is
                        # down or slower than one second (connect included) is reported on stderr and the
                        # stream goes ahead
$ cwhr pin away         # the human decides
```

Sockets: `$XDG_RUNTIME_DIR/cwhr.sock` (0600; one JSON line per request, at most 256 bytes, one deadline per request). Its
face on the session bus (`ch.corbet.Cwhr1`, a state property and a signal) is not built yet: the socket's `state` is the
interface until a second consumer needs the bus. Idle (here but idle) is a refinement for later; the idle lock is untouched.

License: LGPL-3.0-only WITH LGPL-3.0-linking-exception, see `LICENSE.md`.
