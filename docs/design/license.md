# Licenses

How DS Explorer is sold and how a copy knows it is paid for. Written before the code, for the owner to approve.

## What the buyer gets

- **A 14-day trial** of everything, from the first start. No sign-up, no key.
- **After the trial, the basics keep working forever:** browsing, opening, copying, moving, renaming,
  deleting, search, tabs, the preview. Nobody is locked out of their own files.
- **What needs a license after the trial** (the owner decides the final list): the fast copy engine
  (Windows' own copy is used instead), "Paste as one .zip package", the converter and the picture
  tools, the dual pane, themes, and the reminder note going away.
- **Plans:** 1 month, 6 months, 1 year, 2 years, 5 years, 10 years. No lifetime plan.
- **Single:** 1 PC. **Team:** a set number of PCs (for example 5, 10, 25) at a lower price per PC.
  The prices live on the server, not in the app, so they change without a release.
- A license can be moved to another PC from the app ("Remove this PC") or from the website, at most
  3 moves a month, which stops one key being passed round an office.

## The parts

| Part | Where | Holds |
| --- | --- | --- |
| App | this repository, `crates/rf-app/src/license.rs`, Windows parts in `rf-win` | the **public** key only |
| Server | the private `shivam-dynamic` website repository, Vercel functions under `/api/v1/` | the **private** key, Razorpay and database keys, all in Vercel environment variables |
| Database | Supabase (Postgres) with row-level security on every table; only the server can read or write | licenses, devices, orders, events |
| Payments | Razorpay checkout on the website | |

## Rules ReconX broke, and how this keeps them

1. **No secret in any repository, ever.** The private signing key, Razorpay key secret, webhook secret,
   Supabase key and admin login exist only as Vercel environment variables (and in the owner's
   password manager as a backup). The server refuses to start if one is missing; there is no default
   such as `admin`. `.env*` files are in `.gitignore`, and GitHub secret scanning is on.
2. **Nothing in the app can make a license.** The app holds only the Ed25519 *public* key, which can
   check a license but not create one. (ReconX Office signs with a secret inside the app, so anyone can
   mint licenses.)
3. **A license is only made after Razorpay itself says the payment is real:** from Razorpay's webhook,
   whose HMAC signature is checked, or by the server asking Razorpay's API about the order. Never
   because the buyer's browser says "paid". Each order makes at most one license (the order id is
   unique in the table), so a webhook sent twice changes nothing.
4. **Keys cannot be guessed.** A license key is 24 random characters of Crockford's base32 (120 bits)
   and a check character, `DSX-7KQ2M-W9TXR-4HJBN-0PZ5C-V8DEx`: the check is the sum of each
   character's value times its place (1 to 24), modulo 32, so a mistyped key is caught in the app. The server stores only a keyed hash of it (HMAC with a server pepper), so even a
   copy of the database does not reveal working keys. The activation endpoint is rate-limited per
   address and per key.
5. **Turning the clock back does not help.** Every lease carries the server's own time. A clock earlier
   than that, or earlier than the latest time the app has seen, makes the app ask for a fresh lease
   online (with a "check your PC's clock" note); it does not trust the PC.
6. **Deleting files does not restart the trial.** The trial is registered on the server against the
   device, so a reinstall gets the same end date back. A PC that never reaches the server gets the
   14 days from its local record, and nothing more.
7. **Revocation is by expiry, not by a flag the PC keeps.** A lease is valid for 14 days and is renewed
   quietly in the background (once a day when online). A refunded, revoked or moved license stops
   being renewed and ends within 14 days, without the app having to obey a "revoked" setting that
   could simply be edited back.
8. **The PC's identity is not a 32-bit MD5.** The device id is SHA-256 over Windows' `MachineGuid`,
   which stays the same until Windows is installed again (`wmic`, which ReconX uses, is removed from
   current Windows 11). A reinstalled Windows counts as a new PC and the license is moved to it. The
   server keeps only a keyed hash of the id.

## The lease

What the server gives a PC, and what the app checks offline:

```
base64url(payload JSON) "." base64url(Ed25519 signature)

payload: { "v":1, "kid":"2026a", "lic":"L_…", "plan":"team", "months":12, "seats":10,
           "dev":"<device hash>", "iat":<server time>, "lease_exp":<iat + 14 days>,
           "lic_exp":<end of the paid period>, "trial":false, "features":["pro"] }
```

The app accepts a lease when the signature matches one of its embedded public keys (`kid` allows a new
key pair later without breaking old copies), `dev` is this PC, and now is between `iat` (less a day of
clock slack) and `lease_exp`. The signature covers the first part exactly as written (the base64url
text), so the server and the app never have to agree on how JSON is laid out. The lease is kept in
`license.json` in the app's local data folder: it is signed, so changing it only breaks it. The trial
start and the latest time seen are kept there and also under `HKCU\Software\DS Explorer\License`; the
earlier start and the later time win, so deleting one of the two gives nothing. Someone who deletes
both on a PC that never goes online gets a new local trial: the server's record of the device is the
real guard, and a PC that is online gets its first trial date back from it.

## Server endpoints

| Endpoint | Does |
| --- | --- |
| `POST /api/v1/trial` | registers a device's trial, returns a trial lease (or the existing end date) |
| `POST /api/v1/activate` | key + device → checks plan, end date and free seats → lease |
| `POST /api/v1/refresh` | lease + device → a renewed lease while the license is valid |
| `POST /api/v1/deactivate` | frees this PC's seat |
| `POST /api/v1/order` | website: creates a Razorpay order for a plan and seat count (prices from the server's table) |
| `POST /api/v1/razorpay-webhook` | checks the signature, records the payment, makes the license, e-mails the key |
| website "My licenses" | e-mail one-time code sign-in: see keys, devices, remove a PC, renew |
| admin | Supabase sign-in with two-factor; extend, refund or revoke a license, see events |

Every change is written to an `events` table (who, what, when) so a dispute can be traced.

## The app

- **Settings › License:** the state ("Trial: 9 days left", "Team, 10 PCs, 4 in use, until
  17 Dec 2027", "Expired"), a box for the key, **Buy** (opens the website's plans), **Remove this PC**,
  and **Manage devices** (the website).
- Reminders: one note 3 days before the end and one at the end, inside the window. No pop-up at every
  start.
- All network calls run on the background executor. A slow or unreachable server never delays a
  window, and an unreachable server never takes a license away before the lease ends.
- What is sent: the key, the device hash, a device name the user can change, and the app version.
  This goes into `PRIVACY.md`.
- One function decides: `license::pro(cx) -> bool`. Every paid feature asks it, so the list of paid
  features is a short change.

## The honest limit

DS Explorer's source is public (MIT, as the original). Anyone who builds it from source can remove the
check. The license protects the official, signed builds that people download and update, which is
where buyers are; it is not meant to stop a programmer. Code signing (the SignPath setup in
`.signpath/`, or a certificate) makes the official build the one Windows trusts.

## Where it stands

The app's side is built (`crates/rf-app/src/license.rs`, `rf_win::device`, Settings › About › License)
with `LIVE = false`: until the server and the shop are live, every copy has everything, makes no
license request, and the About page says licenses are coming. Turning `LIVE` on is the last step,
after the server is tested against a real lease.

The real key pair (`kid` "2026a") was made on the owner's PC; its public half is in `license.rs` and
its private half is in a file in the owner's Documents folder, to go into Vercel as
`LICENSE_PRIVATE_KEY` and into a password manager. It is not in any repository.

## Building it

1. App: `license.rs`, the device id and DPAPI parts, the Settings page, the trial, `pro()` checks.
   Tests for the lease (good, forged, other PC, expired, clock turned back, unknown `kid`). Uses
   `ed25519-dalek`, `sha2` and `ureq`, which the build already has: no new dependency.
2. Server and database in the website repository, with tests for the webhook signature, one license
   per order, seat counting and rate limits.
3. Website: plans and prices, checkout, the key page and e-mail, "My licenses".
4. A test key pair for development; the real key pair is made once on the owner's PC and goes only
   into Vercel.

## Still to decide

- The prices for each plan, and the team sizes and their discount.
- The final list of paid features after the trial.
- Which service sends the e-mails with the keys (for example Resend; it needs an account).
