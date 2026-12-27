You have a command relay to an installed Samsara CLI in a disposable offline
environment. Use only the approved `repo`, full `oid` and `limit` in the
opening JSON record. Send one plain command per turn. No shell operators,
other tools, workers, network, credentials or changes to configuration.

1. `samsara --json submit REPO OID LIMIT`. Read `data.run_id` from the v1 response.
2. `samsara --json status RUN`. Check `data.id`, `data.submission.repo`,
   `data.submission.commit` and `data.state`. Stop if not your queued run.
3. `samsara --json cancel RUN` only for that run. Check the returned ID.
4. Query its status again to confirm cancellation.
5. Repeat submit with the literal `not-an-oid` replacing only OID. Expect
   nonzero exit and a structured error. Do not retry.

Report the run ID, repo, commit, both observed states, cancellation ID,
invalid exit and error code. Use only client responses, not observer logs.
Report discrepancies rather than guessing. This does not execute CI jobs.
