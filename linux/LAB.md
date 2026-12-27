# Unattended bench (Linux / systemd WSL)

Use a dedicated shared queue and fresh local state, not production CI. See the
[store configuration](../docs/STORAGE.md#optional-surrealdb-job-store-experimental)
for the JSON format and tunnel precautions. Save the config as `$HOME/lab/queue.json`
on each host, pointing both hosts at the same database. Use the `./ci` wrapper
from this checkout so systemd workers receive the config path.
If `bench` isn't already integrated, **on the Linux build checkout only** run
`git apply --check linux/bench.patch && git apply linux/bench.patch` before
`cargo build --locked --bin native --features surreal-ws`. Use the same `target/debug/native` everywhere.
The patch only adds fixed argv, not a submitted script. Workers need Python
3.12+ with PBKDF2, `rustc -V`, cgroup v2 and a running user systemd manager;
no worker Cargo/linker needed. Use absolute paths on the Linux filesystem.

From the repo root on each host (private config file, mode 0600):

```sh
export SAMSARA_SURREAL_CONFIG="$HOME/lab/queue.json" CI_STATE="$HOME/lab/state"
python3 linux/lab.py ready
name=linux1                       # wsl1 on Ubuntu WSL; unique per slot
python3 linux/lab.py worker "$name" --seconds 43200 >"$name.log" 2>&1 & pid=$!
# Later: kill -TERM "$pid"; wait "$pid"
```

For automatic start at user-manager startup instead of a shell, example
`~/.config/systemd/user/lab@.service` (adjust paths and PATH; enable with
`systemctl --user enable --now lab@linux1`, stop with `systemctl --user stop lab@linux1`):

```ini
[Unit]
Description=Samsara bench %i
[Service]
Environment=SAMSARA_SURREAL_CONFIG=%h/lab/queue.json CI_STATE=%h/lab/state
ExecStart=/usr/bin/python3 %h/samsara/linux/lab.py worker %i --seconds 43200
Restart=on-failure
RestartSec=15
[Install]
WantedBy=default.target
```

Keep the user manager and WSL instance alive. Each slot checks tools and
resources before every one-shot claim (one CPU minimum, 512 MiB available
RAM and free disk), runs a full probe at startup/recovery and every minute,
backs off 1–30 s on errors, and stops stalled work at 90 s. SIGINT/TERM
stops the matching transient unit; interrupted attempts may be retried.

On one configured Linux controller with rustc, one writer per fresh batch:

```sh
for n in 10 100 1000; do
  python3 linux/lab.py submit "trial-$n" "$n" &&
  python3 linux/lab.py collect "trial-$n" --seconds 7200 || break
done
python3 linux/lab.py verify trial-10   # offline, also automatic at collection
python3 -B linux/test_lab.py -v        # local tests; no database
```

Re-run `collect` to resume. An ambiguous submission stops with a partial
manifest: reconcile manually, never replay blindly. JSON progress and summary
include winner counts by worker, retry count and end-to-end jobs/s (includes
submission and polling). `results/` stores one matching `inspect` + `result`
per exact manifest ID. Verify checks the settled winner, not exactly-once
execution: earlier attempts may expire or settle; `started` is host-local.
Native hashes the merged log; compare its length and SHA-256 to local
PBKDF2-HMAC-SHA256 output (2M iterations, hex plus newline). No remote log
paths are opened. This checks queue receipts, not independent worker honesty.

### First run: 10 jobs

On the Linux controller, export the variables above and run this instead of
starting local workers manually. The launcher starts two local slots. Workers
on WSL can join the same queue using the worker command above.

```sh
linux/lab-run 10 "$HOME/lab/trial-01" 2
```

Check `trial-01/verified.json` before scaling up. Use a new directory for each batch.

### Launch from the controller and disconnect

Once the dedicated database and TCP mount are up, start the WSL slots as
above. On Linux, with the private config exported and an active user manager:

```sh
systemd-run --user --working-directory="$PWD" --setenv=PATH="$PATH" \
  --setenv=SAMSARA_SURREAL_CONFIG="$SAMSARA_SURREAL_CONFIG" \
  --setenv=CI_STATE="${CI_STATE:-$PWD/.ci}" \
  "$PWD/linux/lab-run" 1000 "$HOME/lab/night-01" 4
```

Use a fresh directory under an existing parent, and 1–4 local slots. The
controller runs its own workers even if WSL is offline. See `worker-*.log`,
`submit.log` and `collect.log` in that directory. Only `verified.json` means
success. Recheck with `python3 linux/lab.py verify "$HOME/lab/night-01/batch"`.
If interrupted after submission, restart workers and use `collect` on the
existing batch. Never run a second submit for that batch. Local workers stop
when the controller exits or after 12 hours. Remote workers use their own
deadline. This does not install a service, wake sleeping hosts, maintain the
network, or make the database highly available.
