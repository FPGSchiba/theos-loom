# loom-gate

Loom's library for the repo contract (`docs/repo-contract.md`): the audit of a component's
default branch, the `loom-contract` check of a pull request, and the Loom GitHub App client that
reads GitHub and posts check runs (`loom_gate::github`).

## Library interfaces (P06)

Other phases build on these:

- `contract::{build_input, evaluate, post, ContractInput}`: `build_input` makes the one
  `ContractInput` of a pull request, `evaluate(&ContractInput) -> Report` runs the registered
  contract rules (R4 to R8), and `post(poster, repo, report, head_sha)` sends the report as the
  check run `loom-contract`. P07's merge gate calls `evaluate` and `post`.
- `audit`: the audit of a default branch (rules R1 to R12 in `rules::audit`).
- `ports`: the seams to the outside world. `GithubReader` and `CheckPoster` are implemented by
  `github::AppClient`; `RunLookup` (`run_for_pr`, returning the `RunRecord` behind a pull
  request, `None` for Jann's own) and `ApprovalLookup` (`approved` for a head sha) are for P05
  (runs) and P07 (approvals) to implement. Until then `loom` treats every PR as having no run and
  no approval. R8 reads the commit trailers `Loom-Story: <key>` and `Loom-Run: <id>`; P05 must
  write them on every commit a run makes.
- `github::{AppConfig, AppClient}`: the Loom GitHub App client (`LOOM_GITHUB_APP_ID`,
  `LOOM_GITHUB_APP_KEY_FILE`). It is built on `reqwest` and `jsonwebtoken` 9 (decision 0039), and
  fails closed when GitHub hides a bypass.
- `testing` (feature `testing`): fakes of the ports, for tests.

## Setting up the Loom GitHub App

Loom talks to GitHub as its own GitHub App, never with your personal token. The App reads a
repository's settings, branch protection and check runs, and posts the `loom-contract` check run
on pull requests. You set it up once, by hand, in GitHub's web pages. Nothing below needs the
code.

In this guide, `<you>` is your GitHub user name, `<sandbox>` the name of the test repository you
create in step 4, and `<app-id>` the number GitHub gives the App in step 3. Replace them with your
own values.

### 1. Create the App

1. On GitHub, click your avatar (top right) → **Settings**.
2. In the left menu, at the bottom: **Developer settings** → **GitHub Apps** → **New GitHub App**.
3. Fill in:
   - **GitHub App name**: a name of your choice, for example `loom-<you>`. It must be unique on
     GitHub; this name shows as the author of the check runs.
   - **Homepage URL**: the URL of the theos-loom repository.
   - **Webhook**: untick **Active**. Loom asks GitHub; GitHub never calls Loom.
4. **Permissions** → **Repository permissions**. Set exactly these, leave every other one at
   "No access":

   | Permission       | Access         |
   |------------------|----------------|
   | Administration   | Read-only      |
   | Checks           | Read and write |
   | Contents         | Read-only      |
   | Metadata         | Read-only (GitHub sets it on its own) |
   | Pull requests    | Read-only      |

   No organization or account permissions. Checks is the only write permission.
5. **Where can this GitHub App be installed?**: **Only on this account**.
6. Click **Create GitHub App**.

### 2. Generate the private key

1. You land on the App's settings page (later: Settings → Developer settings → GitHub Apps →
   your App → **Edit**). Scroll to **Private keys** → **Generate a private key**.
2. Your browser downloads a file named like `<app-name>.<date>.private-key.pem`. This file is the
   App's password: whoever has it can act as the App on every repository it is installed on.

### 3. Note the App id

At the top of the App's settings page ("About"), **App ID** is a number, for example `123456`.
This is `<app-id>`. (It is not the "Client ID", which starts with letters.)

### 4. Create a sandbox repository with a pull request

The live test needs a repository where it may post check runs. Use a throwaway one, never a real
component.

1. Create a new repository `<sandbox>` under your account (GitHub → **+** → **New repository**).
   Make it **Public**, and tick **Add a README file** so it has a `main` branch. Public is simplest:
   the test clones it over HTTPS without credentials. (A private one also works if git on your
   machine can clone it, for example through your normal git login.)
2. On GitHub, open the README, click the pencil (edit), change one line, and at **Commit
   changes** choose **Create a new branch for this commit and start a pull request**. Create the
   pull request. Note its number (the `#N` after its title): that is the sandbox PR.
3. Leave the pull request open.
4. Give the default branch one ruleset: the repository → **Settings** → **Rules** →
   **Rulesets** → **New ruleset** → **New branch ruleset**. Name it `sandbox-main`, set
   **Enforcement status** to **Active**, under **Target branches** click **Add target** →
   **Include default branch**, tick **Restrict deletions**, leave **Bypass list** empty, and click
   **Create**. The live test reads this ruleset back to learn whether GitHub shows the App who
   may bypass it.

### 5. Install the App on the sandbox

1. On the App's settings page, left menu: **Install App** → **Install** next to your account.
2. Choose **Only select repositories**, pick `<sandbox>`, click **Install**.

Later, to let Loom audit and check a component, come back here (**Install App** → the gear next to
your account → **Repository access**) and add the component's repository to the list. Loom finds
the installation on its own; nothing else changes.

### 6. Store the key

Move the downloaded `.pem` file out of your Downloads folder to a folder outside any git
repository, and make it readable only by you.

- **Windows** (PowerShell):

  ```powershell
  New-Item -ItemType Directory -Force "$HOME\.loom"
  Move-Item "$HOME\Downloads\<app-name>.*.private-key.pem" "$HOME\.loom\github-app.pem"
  icacls "$HOME\.loom\github-app.pem" /inheritance:r /grant:r "${env:USERNAME}:R"
  ```

- **Linux or macOS**:

  ```sh
  mkdir -p ~/.loom && chmod 700 ~/.loom
  mv ~/Downloads/<app-name>.*.private-key.pem ~/.loom/github-app.pem
  chmod 600 ~/.loom/github-app.pem
  ```

Never commit the key, copy it into a container, or put it in CI. Loom only ever reads it from the
path you give it, and never prints or logs it.

### 7. Set the environment variables

| Variable                   | Value                                         | Who reads it          |
|----------------------------|-----------------------------------------------|-----------------------|
| `LOOM_GITHUB_APP_ID`       | `<app-id>`                                    | Loom and the live test |
| `LOOM_GITHUB_APP_KEY_FILE` | the full path of the key file from step 6      | Loom and the live test |
| `LOOM_LIVE_SANDBOX_REPO`   | `<you>/<sandbox>`                             | the live test only    |
| `LOOM_LIVE_SANDBOX_PR`     | the number of the sandbox pull request        | the live test only    |

- **Windows** (PowerShell, for the current window):

  ```powershell
  $env:LOOM_GITHUB_APP_ID = "<app-id>"
  $env:LOOM_GITHUB_APP_KEY_FILE = "$HOME\.loom\github-app.pem"
  $env:LOOM_LIVE_SANDBOX_REPO = "<you>/<sandbox>"
  $env:LOOM_LIVE_SANDBOX_PR = "1"
  ```

- **Linux or macOS**:

  ```sh
  export LOOM_GITHUB_APP_ID=<app-id>
  export LOOM_GITHUB_APP_KEY_FILE=~/.loom/github-app.pem
  export LOOM_LIVE_SANDBOX_REPO=<you>/<sandbox>
  export LOOM_LIVE_SANDBOX_PR=1
  ```

### 8. Run the live test

From the root of the theos-loom checkout, in the same window:

```sh
cargo nextest run -p loom-gate --test app_live --run-ignored only
```

It runs two tests, ignored in normal runs and in CI because they need your App:

- `posts_loom_contract_on_the_sandbox_pr` clones the sandbox, computes the contract for the
  sandbox PR, posts it as the `loom-contract` check run, reads the check runs of the PR's head
  back and checks that the newest `loom-contract` was posted by your App.
- `reads_sandbox_protection` reads the sandbox's settings, the rules and branch protection of
  its default branch, and its check runs, all through the App. It checks that it found the
  ruleset of step 4, and that GitHub showed the App the ruleset's bypass list. GitHub shows that
  list only to callers that may edit the ruleset. If it hides it from the App, the audit treats
  every ruleset as one somebody may bypass (it fails closed), and this test fails with a message
  that says so.

**What success looks like.** nextest ends with `2 tests run: 2 passed`. On GitHub, open the
sandbox pull request → **Checks** tab (or the checks list at the bottom of the conversation):
there is a check named **loom-contract**, shown as posted by your App (its name and icon), with a
title like "5 of 5 rules pass" or "4 of 5 rules pass" and the contract's report as its summary.
Whether it passed or failed doesn't matter here; that it is there, from the App, is the proof.

**When it fails**, the message says why:

| Message                                                    | What to do |
|------------------------------------------------------------|------------|
| `the environment variable LOOM_GITHUB_APP_ID: is not set` (or another variable) | Step 7, in the same window you run the test in. |
| `the GitHub App's key file <path>: ...`                    | The path in `LOOM_GITHUB_APP_KEY_FILE` is wrong, not readable, or not the `.pem` from step 2. |
| `the Loom GitHub App is not installed on <you>/<sandbox>`   | Step 5: the App isn't installed on that repository. |
| `GitHub answered 401: ...`                                 | The App id and the key don't belong together (step 3), or your clock is far off. |
| `GitHub answered 403: Resource not accessible by integration` | A permission from step 1 is missing. After changing permissions, accept them on the installation (GitHub asks on the App's installation page). |
| `GitHub answered 404: ...` on the pull request             | `LOOM_LIVE_SANDBOX_PR` is not a pull request of the sandbox. |
| `the sandbox's default branch has no ruleset`              | Step 4.4: add the ruleset. |
| `GitHub hides the bypass actors of the rulesets [...] from the App` | Not a setup mistake: with its current permissions the App can't see who may bypass a ruleset. Pass the message on; whether the App gets more permission is decided separately. |

### Rotating the key

Do this when the key may have leaked, or on a schedule you choose:

1. App settings page → **Private keys** → **Generate a private key**. A second key appears; both
   work.
2. Replace the file at `LOOM_GITHUB_APP_KEY_FILE` with the new one and restart Loom. The
   commands of step 6 do it; on Windows add `-Force` so the old file is overwritten:

   ```powershell
   Move-Item -Force "$HOME\Downloads\<app-name>.*.private-key.pem" "$HOME\.loom\github-app.pem"
   icacls "$HOME\.loom\github-app.pem" /inheritance:r /grant:r "${env:USERNAME}:R"
   ```

   (On Linux or macOS, `mv` overwrites; run the `chmod 600` again.)
3. Run the live test (step 8) to see that the new key works.
4. Back on the App's settings page, click **Delete** next to the old key. From now on the old key
   is useless.

### Revoking the App

- To stop the App acting on one repository: App settings page → **Install App** → gear →
  **Repository access** → remove the repository.
- To stop it everywhere at once: delete every key under **Private keys** (Loom can no longer
  authenticate), or uninstall the App (**Install App** → gear → **Uninstall**), or delete the App
  (**Advanced** → **Delete GitHub App**).
