#!/usr/bin/env node
// Reruns the failed jobs of a "Build and release" run when GitHub's machines were the problem:
// no runner was free, or the runner disappeared during the job. A job with a step that really
// failed is never retried.
// Usage: node scripts/retry-lost-runners.mjs <run id> [--check [attempt]]
//   --check   only say what would be done, for the latest or the given attempt
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const MAX_ATTEMPTS = 12;
const POLL_MS = 60_000;
const RETRY_DELAY_MS = 5 * 60_000;

/** Decides from the jobs of a finished run: 'retry', or the reason not to. */
export function decide(run, jobs, newestRunId) {
  if (run.conclusion !== 'failure') return `the run ended as ${run.conclusion}`;
  const failed = jobs.filter((job) => ['failure', 'cancelled', 'timed_out'].includes(job.conclusion));
  if (failed.length === 0) return 'no failed jobs found';
  const broken = failed.find((job) =>
    (job.steps ?? []).some((step) => ['failure', 'timed_out'].includes(step.conclusion)));
  if (broken) return `"${broken.name}" really failed`;
  // Rerunning an outdated run would cancel or compete with the newer one.
  if (newestRunId !== run.id) return 'a newer run exists for the same branch or tag';
  if (run.run_attempt >= MAX_ATTEMPTS) return `giving up after ${run.run_attempt} attempts`;
  return 'retry';
}

const repo = process.env.GITHUB_REPOSITORY ?? 'nooblk-98/gmaildock';
const gh = (...args) => execFileSync('gh', args, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
const api = (path) => JSON.parse(gh('api', `repos/${repo}/actions/${path}`));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function inspect(id, attempt) {
  const run = api(attempt ? `runs/${id}/attempts/${attempt}` : `runs/${id}`);
  if (run.status !== 'completed') return { run };
  const { jobs } = api(`runs/${id}/attempts/${run.run_attempt}/jobs?per_page=100`);
  const query = new URLSearchParams({ branch: run.head_branch, event: run.event, per_page: '1' });
  const newest = api(`workflows/${run.workflow_id}/runs?${query}`).workflow_runs[0];
  return { run, decision: decide(run, jobs, newest?.id) };
}

async function main() {
  const [id, flag, attempt] = process.argv.slice(2);
  if (!/^\d+$/.test(id ?? '') || (flag && flag !== '--check')) {
    throw new Error('Usage: node scripts/retry-lost-runners.mjs <run id> [--check [attempt]]');
  }
  if (flag) {
    const { run, decision } = inspect(id, attempt);
    console.log(`Attempt ${run.run_attempt}: ${decision ?? run.status}`);
    return;
  }
  let errors = 0;
  // Follows the run through all its attempts, so it does not matter whether a rerun triggers
  // this workflow again.
  for (;;) {
    try {
      const { run, decision } = inspect(id);
      if (decision && decision !== 'retry') {
        console.log(`Attempt ${run.run_attempt}: ${decision}`);
        return;
      }
      if (decision === 'retry') {
        console.log(`Attempt ${run.run_attempt} lost its runner; retrying in ${RETRY_DELAY_MS / 60_000} minutes`);
        await sleep(RETRY_DELAY_MS);
        // Someone may have started a rerun or a newer run in the meantime.
        const current = inspect(id);
        if (current.decision === 'retry') gh('run', 'rerun', id, '--failed', '--repo', repo);
      }
      errors = 0;
    } catch (error) {
      errors += 1;
      console.warn(`GitHub request failed (${errors}): ${error.message}`);
      if (errors >= 10) throw error;
    }
    await sleep(POLL_MS);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
