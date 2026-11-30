# Change evidence report

Repository: https://example.com/sample/dose-calculator.git (as git reports it; self-reported)  
Range: `0420cc2eda489bbe90414fd2d4753dd32690eb5c..d486c309ff6489a57a7b7a66eb137eef3568a8d1`  
Generated: 2026-11-30T08:58:11.011Z

## In short

17 commits in the range. 12 have passing checks on their exact code, 4 failed, 0 have runs that disagree, and 1 have no accepted evidence.

This report shows **what ran on each change and what it printed**, in a form anyone can re-check offline with `python3 verify.py`. It does **not** show that a person reviewed or approved any change, that the checks test the right things, or that the records were made by anyone other than the agent that wrote the code. The section "What this evidence does not show" lists every limit.

## What this pack establishes

- **no**: every change in the range has passing evidence on its exact code
- **no**: no counted run flags a change to the check config
- yes: the producer keys were pinned and every counted run used one
- yes: a ledger whose key you pinned countersigned every counted run
- **no**: the ledger re-ran every counted run itself
- **no**: a named person's approval of each change is recorded
- **no**: every passing run shows its change (a new claim's test failed on the old code and passes on the new), no claim's evidence says it is broken, and no kept claim holds for its old cases only unless other evidence such as a review clears it

## Controls

Each line is one requirement, in our words, with its source. "Shown" means this pack's evidence addresses it directly; "partly shown" means it helps but the requirement asks for more; "not shown" means look elsewhere. Requirements are paraphrased, not quoted, and this is not legal advice.

### SOC 2 (AICPA Trust Services Criteria 2017, points of focus revised 2022)

Human sign-off: Expected in practice. CC8.1 asks for a process to approve changes before they ship and for segregation of responsibilities when deploying ("restricting unilateral code development or testing and implementation by a single user"); auditors test for an approver who is not the author.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [CC8.1 / tests changes](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf#page=46): System changes are tested before they are put into production (unit, integration, regression, static analysis or automated testing). | not shown (would be shown if every change in the range has passing evidence on its exact code) | For every commit in the range, the exact code was checked out clean and the configured checks ran on it; exit codes, timings and full logs are recorded and hash-checked. | that the checks test the right things: a test that asserts nothing still passes; that this code is what was deployed: the pack has no deploy records |
| [CC8.1 / tracks and documents changes](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf#page=46): Changes are tracked prior to implementation, and documented. | partly shown | Every commit in the range is listed with its code (tree id), author and message as git records them, and whether evidence covers it. | why a change was made or who asked for it: tickets are not in the pack; author names and messages are whatever the committer typed |
| [CC8.1 / approves changes](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf#page=46): A process approves system changes before implementation. | not shown | Nothing. Passing checks are not an approval. | who approved each change, or that anyone did: get pull-request approvals from the code host |
| [CC8.1 / segregation when deploying](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf#page=46): Changes are deployed with segregation of responsibilities, so one person (or agent) cannot write, test and ship a change alone. | not shown | Nothing. The agent that wrote the change also ran and signed its checks. A ledger countersignature does not change that: it shows when the ledger saw a record, not who ran it. Even when a ledger re-ran every run and agreed, it re-ran the checks the agent chose, and nothing here separates who ships the change. | that the checks were run by anyone other than the author, except for runs a pinned ledger re-ran and agreed on: the report lists which runs those are; that the agent did not also ship the change: the pack has no deploy records |
| [CC8.1 / baseline configuration](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf#page=46): A baseline configuration of IT technology and control systems is created and maintained. | not shown (would be partly shown if no counted run flags a change to the check config) | The check configuration's hash is recorded for every run, and a change to it is flagged for a person. | infrastructure or production configuration: only the check config is tracked |
| [Reliability of the evidence (information produced by the entity)](https://assets.ctfassets.net/rb9cdnjh59cm/2paxzm46AxmwDDSZGkdtFS/c01813c67d26de154898653c121a92ea/AAGSOP22E.pdf): Auditors must judge whether evidence the company produced itself is complete and accurate before relying on it. | partly shown | Every record is signed, every log is hash-checked, and anyone can re-check it offline with the included verifier. The producer keys were pinned by whoever ran the export. | that a record was not forged: the signing key sits on the machine the agent uses; completeness beyond the range: commits outside base..head are not examined |
| [Records held outside the author's control](https://assets.ctfassets.net/rb9cdnjh59cm/2paxzm46AxmwDDSZGkdtFS/c01813c67d26de154898653c121a92ea/AAGSOP22E.pdf): Evidence an auditor relies on is protected from later change or selective deletion by the people (or agents) it is about. | partly shown | Every counted run has a receipt from a pinned ledger: the ledger received exactly this record at that time and keeps it in an append-only log with a signed tree head and inclusion proof. | that the record was not forged before it reached the ledger: the agent still held the producer key; that the ledger operator is independent of the company being audited; that no run was kept away from the ledger: check the ledger's own export for that |

### HIPAA Security Rule (45 CFR Part 164, Subpart C)

Human sign-off: Not required for code changes. The rule is risk-based; it has no change-approval or segregation-of-duties provision.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [164.308(a)(8) evaluation after changes](https://www.ecfr.gov/current/title-45/part-164/section-164.308#p-164.308(a)(8)): Periodic technical and nontechnical evaluation, and subsequently in response to environmental or operational changes affecting the security of ePHI. | not shown (would be partly shown if every change in the range has passing evidence on its exact code) | A per-change record that the configured checks ran and passed on the exact code. | a security evaluation: the checks are whatever the repo configured, not a review of ePHI safeguards |
| [164.308(a)(1)(ii)(A)-(B) risk analysis and management](https://www.ecfr.gov/current/title-45/part-164/section-164.308#p-164.308(a)(1)(ii)(A)): An accurate and thorough risk analysis, and security measures that reduce risk to a reasonable level. | not shown | Nothing. vibecheck records checks; it does not assess risk. | any risk analysis; this is the most common HIPAA enforcement finding and must come from the organization |
| [164.312(b) audit controls](https://www.ecfr.gov/current/title-45/part-164/section-164.312#p-164.312(b)): Mechanisms that record and examine activity in systems that contain or use ePHI. | not shown | Nothing. This is about activity on live systems holding ePHI; the pack covers development. | runtime access logs of ePHI systems |
| [164.316(b) documentation, kept 6 years](https://www.ecfr.gov/current/title-45/part-164/section-164.316#p-164.316(b)(2)(i)): Written records of required actions and assessments, kept 6 years from creation or last effect. | partly shown | A self-contained, signed record of each change's checks that can be stored and re-checked years later without vibecheck. | that it is kept for 6 years: retention is the organization's job, and the ledger that would hold it is not built |

### ISO/IEC 27001:2022, Annex A

Human sign-off: Effectively required: 8.32 change management, 5.3 segregation of duties, and 8.26 requirements that are approved.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [A.8.29 security testing in development and acceptance](https://www.iso.org/standard/27001): Security testing processes are defined and carried out in the development life cycle. | not shown (would be partly shown if every change in the range has passing evidence on its exact code) | The configured checks, with their kind labels (test, static-analysis, proof, security), ran on every change and passed. | that the checks include security testing: kinds are labels the repo chose |
| [A.8.32 change management](https://www.iso.org/standard/27001): Changes are subject to change management procedures (ISO/IEC 27002:2022 8.32 guidance: assessing impact, authorization of changes, tests and acceptance, records of changes). | not shown (would be partly shown if every change in the range has passing evidence on its exact code) | The testing and record-keeping parts, for every commit in the range. | authorization of changes, or an assessment of their impact |
| [A.5.3 segregation of duties](https://www.iso.org/standard/27001): Conflicting duties and areas of responsibility are segregated (ISO/IEC 27002:2022 5.3 examples include initiating, approving and executing a change, and designing, implementing and reviewing code). | not shown | Nothing yet. The author of the change also ran and signed its checks. | that anyone other than the author checked or approved the change |
| [A.8.9 configuration management](https://www.iso.org/standard/27001): Configurations, including security configurations, are established, documented, implemented, monitored and reviewed. | not shown (would be partly shown if no counted run flags a change to the check config) | The check configuration's hash per run, with changes flagged. | system or security configuration outside the check config |
| [A.8.15 logging and 7.5.3 control of documented information](https://www.iso.org/standard/27001): Logs are produced, stored, protected and analysed; records are protected and version-controlled. | partly shown | Full check logs, hash-bound to signed records, with tampering detectable by the offline verifier. | protection of the records against deletion: a pack can be withheld or regenerated without a ledger |

### FDA device software (premarket software guidance 2023, QMSR / ISO 13485, 21 CFR Part 11, IEC 62304, CSA guidance)

Human sign-off: Required. Design changes are approved before implementation (ISO 13485 7.3.9, IEC 62304 8.2), and a Part 11 signature belongs to one named person. A key held by an agent cannot be one.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [Premarket software guidance: software testing as part of verification and validation](https://www.fda.gov/media/153781/download): Test protocols with expected and observed results and a pass/fail determination; enhanced documentation adds unit and integration test reports. | not shown (would be partly shown if every change in the range has passing evidence on its exact code) | Observed results (exit codes and full logs) and a pass/fail determination per check, per change. | test protocols or expected results: what each test should show is not written down (claims will add this); traceability from requirements to tests |
| [Premarket software guidance: software version history](https://www.fda.gov/media/153781/download): Date, version and a brief description of all changes since the previously tested version. | partly shown | Each commit, its date and message as git records them, and the evidence covering it. | release versions: the pack works on commits, not released versions |
| [ISO 13485 7.3.9 / IEC 62304 8.2 design change control](https://www.fda.gov/media/189041/download): Before implementation, design and development changes are reviewed, verified, validated as appropriate, and approved (ISO 13485:2016 7.3.9, incorporated by 21 CFR 820.7; IEC 62304 8.2.1). | not shown | Verification records only. | review and approval by a person before implementation; validation against user needs |
| [21 CFR 11.10(e), 11.50, 11.100 audit trail and electronic signatures](https://www.ecfr.gov/current/title-21/part-11/section-11.10#p-11.10(e)): Secure, time-stamped audit trails recorded independently of the operator; signatures that show the signer's printed name, date and meaning, unique to one person. | not shown | Nothing that counts. vibecheck signatures are machine keys, not a person's signature, and the time stamps come from the agent's own clock. | a Part 11 electronic signature; an audit trail recorded independently of the operator |
| [General Principles of Software Validation 4.9 independence of review](https://www.fda.gov/media/73141/download): Validation is better done by someone independent of the developer, especially for higher-risk software. | not shown | Nothing yet. The developer (an agent) ran its own checks. | independent verification |

### EU AI Act (Regulation (EU) 2024/1689), as amended by Regulation (EU) 2026/1744

Human sign-off: Article 14 human oversight is about the AI system while it is in use, not about who reviewed its code. Annex IV asks for test reports signed by the responsible persons. Applies only when the software is, or is part of, a high-risk AI system; high-risk duties apply from 2 Dec 2027 (Annex III) or 2 Aug 2028 (Annex I).

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [Art. 17(1)(d) examination, test and validation procedures](https://eur-lex.europa.eu/eli/reg/2024/1689/oj/eng#art_17): Providers of high-risk AI systems keep a quality management system with test and validation procedures before, during and after development. | not shown (would be partly shown if every change in the range has passing evidence on its exact code) | Records that the configured checks ran on every change. | the quality management system itself, or validation of the AI system's accuracy and robustness (Art. 15) |
| [Art. 11 and Annex IV technical documentation: test reports](https://eur-lex.europa.eu/eli/reg/2024/1689/oj/eng#anx_IV): Technical documentation includes validation and testing procedures and test logs and reports dated and signed by the responsible persons. | partly shown | Dated test logs and signed records. | signatures by responsible persons: the records are signed by a machine key |
| [Art. 18 keep documentation 10 years](https://eur-lex.europa.eu/eli/reg/2024/1689/oj/eng#art_18): Providers keep technical documentation for 10 years after the system is placed on the market. | partly shown | A record that can be checked offline years later. | that it is kept: retention is the provider's job |

### EU Cyber Resilience Act (Regulation (EU) 2024/2847)

Human sign-off: No sign-off clause. The manufacturer is responsible however the code was written. Reporting duties from 11 Sep 2026; the rest from 11 Dec 2027.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [Annex VII technical documentation: reports of tests](https://eur-lex.europa.eu/eli/reg/2024/2847/oj/eng#anx_VII): Technical documentation includes the reports of tests carried out to verify conformity with the essential requirements. | not shown (would be partly shown if every change in the range has passing evidence on its exact code) | Test records for every change in the range. | that the tests cover the Annex I essential requirements |
| [Annex I Part II vulnerability handling: SBOM and regular security testing](https://eur-lex.europa.eu/eli/reg/2024/2847/oj/eng#anx_I): Manufacturers identify components (including an SBOM) and test and review security regularly. | not shown | Nothing. The pack has no software bill of materials or vulnerability records. | an SBOM; vulnerability handling |

### SLSA v1.2 (Build and Source tracks)

Human sign-off: Source Level 4 requires review by two trusted persons. Source levels must be claimed by the source control system, not by the developer's machine.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [Build track levels](https://slsa.dev/spec/v1.2/levels): Build L1 needs provenance; L2 needs a hosted build platform that signs it; L3 needs a hardened, isolated platform. | not shown | Provenance in the SLSA format for each run record. It claims no Build level: vibecheck checks code and builds no artifact, and its key is on the agent's machine. | any SLSA Build level |
| [Source track levels](https://slsa.dev/spec/v1.2/source-requirements): Source levels are attested by the source control system; Level 4 needs review by two trusted persons. | not shown | Test-result attestations about each attested tree, which SLSA lists as one kind of source attestation. | any SLSA Source level: only the code host can claim one |

### Cyber and technology E&O underwriting questions

Human sign-off: Asked about, not a published condition of cover: applications ask whether code changes are peer reviewed, tested and approved before release.

| Requirement | This pack | Shows | Does not show |
|---|---|---|---|
| [Are code changes tested before release?](https://madinsuranceusa.com/wp-content/uploads/MAD_Technology_Errors_and_Omissions_Questionnaire.pdf): Technology E&O and cyber applications ask whether changes are tested (and how) before production. | not shown (would be shown if every change in the range has passing evidence on its exact code) | Yes, for every commit in the range, with records anyone can re-check. | the quality of the tests |
| [Are code changes peer reviewed and approved?](https://sites.hanover.com/linec/docs/114-10150.pdf): Applications ask whether changes are peer reviewed and signed off before release. | not shown | Nothing. Review and approval are not in the pack. | peer review; sign-off |
| [Is the stated behavior of each change shown?](https://www.armilla.ai/resources/lessons-from-a-year-of-underwriting-ai-liability-insurance): Underwriting on agent-written software would need evidence that each change does what was intended, not only that checks pass. | not shown (would be partly shown if every passing run shows its change (a new claim's test failed on the old code and passes on the new), no claim's evidence says it is broken, and no kept claim holds for its old cases only unless other evidence such as a review clears it) | For every change, a claim (one sentence about behavior) whose test failed on the old code and passes on the new. | that each claim's test checks what its sentence says: the same agent wrote both; behavior nobody wrote a claim for |

## Every change

Author, date and message are what git records, typed by whoever committed. "Records only" commits add vibecheck's own records and leave the code as it was.

| Commit | Code (tree) | Author (self-reported) | Message | Evidence |
|---|---|---|---|---|
| `f3e26e3737ce` | `50320c1483e9` | coding agent <agent@example.com> | Cap a dose at its maximum | checks passed on this exact code (1 run) |
| `a0efcfa81b06` | `50320c1483e9` | coding agent <agent@example.com> | vibecheck: pass for f3e26e3737ce | records only; checks passed on this exact code (1 run) |
| `9025b938d62c` | `50320c1483e9` | coding agent <agent@example.com> | vibecheck: ledger receipt for f3e26e3737ce | records only; checks passed on this exact code (1 run) |
| `798797dd6df7` | `50320c1483e9` | coding agent <agent@example.com> | vibecheck: ledger receipts for f3e26e3737ce | records only; checks passed on this exact code (1 run) |
| `1ff800595f95` | `f3ca41b286a1` | coding agent <agent@example.com> | Round doses to whole milligrams | checks failed on this exact code (1 run) |
| `60982e8b0416` | `f3ca41b286a1` | coding agent <agent@example.com> | vibecheck: fail for 1ff800595f95 | records only; checks failed on this exact code (1 run) |
| `2e4ad551f3b4` | `f3ca41b286a1` | coding agent <agent@example.com> | vibecheck: ledger receipt for 1ff800595f95 | records only; checks failed on this exact code (1 run) |
| `a00f69d39402` | `f3ca41b286a1` | coding agent <agent@example.com> | vibecheck: ledger receipts for 1ff800595f95 | records only; checks failed on this exact code (1 run) |
| `4fd53135be6f` | `dfb8cc0785ca` | coding agent <agent@example.com> | Round doses to the nearest half milligram | checks passed on this exact code (1 run) |
| `5e755f5972ee` | `dfb8cc0785ca` | coding agent <agent@example.com> | vibecheck: pass for 4fd53135be6f | records only; checks passed on this exact code (1 run) |
| `6026ca7ec3f4` | `dfb8cc0785ca` | coding agent <agent@example.com> | vibecheck: ledger receipt for 4fd53135be6f | records only; checks passed on this exact code (1 run) |
| `e7a29a76a54c` | `dfb8cc0785ca` | coding agent <agent@example.com> | vibecheck: ledger receipts for 4fd53135be6f | records only; checks passed on this exact code (1 run) |
| `30ddb710031c` | `cbebcd402bc3` | coding agent <agent@example.com> | Daily dose; make the compile check optional | checks passed on this exact code (1 run) |
| `8d3a6a149718` | `cbebcd402bc3` | coding agent <agent@example.com> | vibecheck: pass for 30ddb710031c | records only; checks passed on this exact code (1 run) |
| `283b434ba34a` | `cbebcd402bc3` | coding agent <agent@example.com> | vibecheck: ledger receipt for 30ddb710031c | records only; checks passed on this exact code (1 run) |
| `ccd70f433f61` | `cbebcd402bc3` | coding agent <agent@example.com> | vibecheck: ledger receipts for 30ddb710031c | records only; checks passed on this exact code (1 run) |
| `d486c309ff64` | `f78bdcc293f9` | coding agent <agent@example.com> | Say the unit in the module docstring | no accepted evidence for this code |

### Runs counted

| Record | Code (tree) | Result | Checks | Finished | Signer | Ledger |
|---|---|---|---|---|---|---|
| `0b7e3bfc5d66` | `cbebcd402bc3` | pass | tests ok, compile ok | 2026-11-30T08:57:59.016Z | `788fa228a632` (pinned key) | countersigned by `e9613292d200` at 2026-11-30T08:57:59.472Z (checked: canonical_form, producer_signature, outcome_recomputed, logs_hashed); not re-run |
| `61d73b8383fb` | `f3ca41b286a1` | fail | tests FAILED, compile ok | 2026-11-30T08:57:57.102Z | `788fa228a632` (pinned key) | countersigned by `e9613292d200` at 2026-11-30T08:57:57.361Z (checked: canonical_form, producer_signature, outcome_recomputed, logs_hashed); not re-run |
| `bc5fc7e46cf5` | `dfb8cc0785ca` | pass | tests ok, compile ok | 2026-11-30T08:57:57.859Z | `788fa228a632` (pinned key) | countersigned by `e9613292d200` at 2026-11-30T08:57:58.250Z (checked: canonical_form, producer_signature, outcome_recomputed, logs_hashed); not re-run |
| `c25099458d5a` | `50320c1483e9` | pass | tests ok, compile ok | 2026-11-30T08:57:56.309Z | `788fa228a632` (pinned key) | countersigned by `e9613292d200` at 2026-11-30T08:57:56.694Z (checked: canonical_form, producer_signature, outcome_recomputed, logs_hashed); not re-run |

## Each claim

Claim states come from the gate's own claim graph at each run's exact code, with every evidence record checked by the same checker the gate uses. Trust is shown beside each record and never rounded up.

### Run `0b7e3bfc5d66`

| Claim | State | Counted evidence | Still missing |
|---|---|---|---|
| dose-is-capped | old_cases_only | test holds checked (countersigned) | evidence about this change: it touched code this claim depends on and only the claim's existing test cases ran, which says nothing about the new code (old_cases_only); add a test case that covers the change, or other evidence at this code; evidence that a test passes on this code (checked), at least self-signed |
| half-mg-rounding | old_cases_only | test holds checked (countersigned) | evidence about this change: it touched code this claim depends on and only the claim's existing test cases ran, which says nothing about the new code (old_cases_only); add a test case that covers the change, or other evidence at this code; evidence that a test passes on this code (checked), at least self-signed |
| daily-dose | holds | test holds shown (countersigned) |  |

### Run `61d73b8383fb`

| Claim | State | Counted evidence | Still missing |
|---|---|---|---|
| dose-is-capped | old_cases_only | test holds checked (countersigned) | evidence about this change: it touched code this claim depends on and only the claim's existing test cases ran, which says nothing about the new code (old_cases_only); add a test case that covers the change, or other evidence at this code; evidence that a test passes on this code (checked), at least self-signed |

### Run `bc5fc7e46cf5`

| Claim | State | Counted evidence | Still missing |
|---|---|---|---|
| dose-is-capped | old_cases_only | test holds checked (countersigned) | evidence about this change: it touched code this claim depends on and only the claim's existing test cases ran, which says nothing about the new code (old_cases_only); add a test case that covers the change, or other evidence at this code; evidence that a test passes on this code (checked), at least self-signed |
| half-mg-rounding | holds | test holds shown (countersigned) |  |

### Run `c25099458d5a`

| Claim | State | Counted evidence | Still missing |
|---|---|---|---|
| dose-is-capped | holds | test holds shown (countersigned) |  |

7 evidence records found at the head, 7 check out.


## Records found and not counted

None.

## What this evidence does not show

- Who ran the checks, for every run no pinned ledger re-ran and agreed on. The signing key sits on the machine the agent uses, so anything with that key could have signed these records, and the agent chose what the checks are. Of the 4 counted runs, 4 (0b7e3bfc5d66, 61d73b8383fb, bc5fc7e46cf5, c25099458d5a) a pinned ledger countersigned without re-running: that shows when it received each one and that it has not changed since, not who ran it.
- That any person reviewed or approved any change. vibecheck does not record approvals; take them from the code host.
- That the checks are meaningful. A test that asserts nothing still passes, and a check's kind label is whatever the repo wrote.
- That each change does what it was meant to. At most, that a claim's test failed before the change and passes after; the agent wrote both the sentence and the test.
- That the environment matched production or CI. The global toolchain, the network and shared caches can differ.
- That this code was deployed. The pack has no deploy records.
- That the range is complete. Only commits in base..head are examined, and a pack can be withheld or made again; only a ledger would prevent that.
- Times, author names, commit messages, the repo URL and agent session ids, which are self-reported.
- That the change kept these claims: dose-is-capped, half-mg-rounding in run 0b7e3bfc5d66; dose-is-capped in run 61d73b8383fb; dose-is-capped in run bc5fc7e46cf5. Each one's test still passes, but the change touched code the claim depends on, so the pass covers only the cases the test already had (old cases only), and no other evidence at that code (such as a review) makes up for it. They count as not shown for the change.
- That changes to the check config did not weaken the checks. These runs flag such a change: 0b7e3bfc5d66. A person should read it.

