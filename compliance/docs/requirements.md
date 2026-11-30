# What auditors, regulators and insurers ask for about software changes

Research notes behind `controls.toml`, as of 28 Nov 2026. Requirements are paraphrased unless in quotes; every quote below was checked against its source text on 28 Nov 2026. ISO and IEC standards are paywalled: their wording was compared across public copies that agree word for word, and should be checked against a licensed copy before a document goes to an auditor. None of this is legal advice.

## The one-line answer

Every framework below wants **tested changes with records**, which vibecheck gives. Most also want **someone other than the author to approve or check the change**, which vibecheck does not give yet: the agent that writes the code also holds the key that signs the evidence. A ledger that re-runs whole runs under its own account, for repos it mirrors, closes part of that gap for the runs it re-ran; the report lists which those are. A named human's approval is still required by FDA rules and is strongly expected by SOC 2 and ISO 27001 auditors.

| Framework | Does it need a human to approve changes? |
|---|---|
| SOC 2 CC8.1 | Expected in practice. Points of focus (p. 46): "A process is in place to approve system changes prior to implementation", and deploy "with consideration of segregation of responsibilities". |
| HIPAA Security Rule | No. Risk-based; no change-approval or segregation clause. |
| ISO/IEC 27001:2022 | Effectively yes: 8.32 change management, 5.3 segregation of duties. |
| FDA (QMSR / ISO 13485, Part 11, IEC 62304) | Yes. Design changes are approved before implementation; a Part 11 signature is "unique to one individual". Hard blocker. |
| EU AI Act | Not for development. Art. 14 oversight is "during the period in which [the system is] in use". Annex IV asks for test reports "signed by the responsible persons". |
| EU Cyber Resilience Act | No sign-off clause; the manufacturer is responsible however the code was written. |
| SLSA Source track | Only Level 4 ("two trusted persons"). Levels are claimed by the source control system. |
| Insurers | Asked about on applications, not a published condition of cover. |

## SOC 2

Source: [AICPA 2017 TSC, points of focus revised 2022](https://www.aicpa-cima.com/resources/download/2017-trust-services-criteria-with-revised-points-of-focus-2022).

- **CC8.1:** "The entity authorizes, designs, develops or acquires, configures, documents, tests, approves, and implements changes to infrastructure, data, software, and procedures to meet its objectives."
- Points of focus include: Authorizes Changes; Tracks System Changes; Tests System Changes ("unit, integration, regression, static and dynamic application source code, quality assurance, or automated testing"); Approves System Changes; Deploys System Changes (segregation, "restricting unilateral code development or testing and implementation by a single user"); Creates Baseline Configuration; emergency changes; patches.
- Page numbers below are the [TSC PDF](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf)'s. CC8.1 is on p. 45; its points of focus Tests, Approves and Deploys System Changes are on [p. 46](https://assets.ctfassets.net/rb9cdnjh59cm/5jT1narHNQNzt4JGlkd1gr/248661d08e42531329d147782a6f8854/Trust-services-criteria.pdf#page=46). The CC8.1 point of focus says "segregation of responsibilities"; the words "segregation of duties" belong to CC5.1.
- CC3.4 (p. 29): "The entity identifies and assesses changes that could significantly impact the system of internal control."
- CC5.1 point of focus (p. 32): "Addresses Segregation of Duties — Management segregates incompatible duties and, where such segregation is not practical, management selects and develops alternative control activities."
- CC6.1 (p. 34) logical access; CC6.8 (p. 39) "prevent or detect and act upon the introduction of unauthorized or malicious software"; CC7.1 (p. 40) "detection and monitoring procedures to identify (1) changes to configurations that result in the introduction of new vulnerabilities".
- **What a Type II auditor does:** reconciles the full population of changes (merged PRs against deploys), samples them (often about 25 from 250+), and traces each through ticket, approval, passing CI and deploy. Common exceptions are self-approval, bypassed branch protection, and "tested locally" with no record ([AICPA SOC guide](https://assets.ctfassets.net/rb9cdnjh59cm/2paxzm46AxmwDDSZGkdtFS/c01813c67d26de154898653c121a92ea/AAGSOP22E.pdf); [Linford & Co](https://linfordco.com/blog/change-risks)).
- **Evidence the company produces itself** must be shown to be complete and accurate before an auditor relies on it. A self-signed vibecheck record is exactly that kind of evidence.
- No AICPA guidance yet on AI agents as approvers.

## HIPAA Security Rule

Source: [45 CFR 164 Subpart C](https://www.ecfr.gov/current/title-45/subtitle-A/subchapter-C/part-164/subpart-C), eCFR current to 25 Nov 2026.

- [164.308(a)(1)(ii)(A)](https://www.ecfr.gov/current/title-45/part-164/section-164.308#p-164.308(a)(1)(ii)(A)): "Conduct an accurate and thorough assessment of the potential risks and vulnerabilities"; (B): "Implement security measures sufficient to reduce risks and vulnerabilities to a reasonable and appropriate level" (the most common enforcement finding).
- [164.308(a)(8)](https://www.ecfr.gov/current/title-45/part-164/section-164.308#p-164.308(a)(8)): "a periodic technical and nontechnical evaluation, … subsequently, in response to environmental or operational changes affecting the security of electronic protected health information".
- [164.312(b)](https://www.ecfr.gov/current/title-45/part-164/section-164.312#p-164.312(b)): mechanisms "that record and examine activity in information systems that contain or use electronic protected health information"; [164.312(c)(1)](https://www.ecfr.gov/current/title-45/part-164/section-164.312#p-164.312(c)(1)): "protect electronic protected health information from improper alteration or destruction".
- [164.316(b)(2)(i)](https://www.ecfr.gov/current/title-45/part-164/section-164.316#p-164.316(b)(2)(i)): "for 6 years from the date of its creation or the date when it last was in effect, whichever is later".
- **The proposed update** (NPRM, 90 FR 898, Jan 2025) is not final; the Unified Agenda projects July 2027 ([reginfo](https://www.reginfo.gov/public/do/eAgendaViewRule?pubId=202510&RIN=0945-AA22)).

## ISO/IEC 27001:2022

Annex A text from Table A.1: 5.3 "Conflicting duties and conflicting areas of responsibility shall be segregated."; 8.25 secure development rules; 8.26 requirements "identified, specified and approved"; 8.28 secure coding; 8.29 "Security testing processes shall be defined and implemented in the development life cycle."; 8.31 separation of environments; 8.32 "Changes to information processing facilities and information systems shall be subject to change management procedures."; 8.9 "Configurations, including security configurations, of hardware, software, services and networks shall be established, documented, implemented, monitored and reviewed."; 8.15 "Logs that record activities, exceptions, faults and other relevant events shall be produced, stored, protected and analysed."; clause 7.5.3 covers storage and preservation, "control of changes (e.g. version control)", and retention. ISO/IEC 27002:2022 guidance for 8.32 lists "planning and assessing the potential impact of changes", "authorization of changes", "tests and acceptance of tests for the changes" and "maintaining records of changes". Its 5.3 examples of duties to separate include "initiating, approving and executing a change" and "designing, implementing and reviewing code".

## FDA device software

- **Premarket software guidance** (June 2023, [PDF](https://www.fda.gov/media/153781/download)): Basic or Enhanced documentation. Needs a "System level test protocol including expected results, observed results, pass/fail determination, and system level test report" (Enhanced adds unit and integration); a version history with "date, version number, and a brief description of all changes relative to the previously tested software version"; and unresolved anomalies.
- **QMSR** (21 CFR 820, effective 2 Feb 2026) incorporates ISO 13485:2016. Design change control is 7.3.9: "Before implementation, the changes shall be: a) reviewed; b) verified; c) validated, as appropriate; d) approved." FDA quotes it in its [QMSR training slides](https://www.fda.gov/media/189041/download) (slide 30). The QMSR preamble (89 FR 7496) does not quote 7.3.9.
- **21 CFR Part 11** ([11.10(e)](https://www.ecfr.gov/current/title-21/part-11/section-11.10#p-11.10(e)), [11.50(a)(3)](https://www.ecfr.gov/current/title-21/part-11/section-11.50#p-11.50(a)(3)), [11.100(a)](https://www.ecfr.gov/current/title-21/part-11/section-11.100#p-11.100(a))): 11.10(e) "secure, computer-generated, time-stamped audit trails to independently record the date and time of operator entries and actions"; 11.50 printed name, date and time, and "meaning (such as review, approval, responsibility, or authorship)"; 11.100(a) "unique to one individual". **A key held by an agent cannot be a Part 11 signature.**
- **General Principles of Software Validation** (2002, [PDF](https://www.fda.gov/media/73141/download)) 4.9: "Self-validation is extremely difficult. When possible, an independent evaluation is always better, especially for higher risk applications." Still in force: the PDF's FDA cover note says the CSA guidance supersedes only Section 6.
- **Computer Software Assurance** guidance (superseded and reissued 3 Feb 2026 for "Quality Management System Software", [page](https://www.fda.gov/regulatory-information/search-fda-guidance-documents/computer-software-assurance-production-and-quality-management-system-software)): covers tools used in the quality system, so vibecheck itself would need assurance if a device maker used it. Records should include who tested and when, and review and approval "when appropriate".
- **IEC 62304** Ed. 1.1: 5.5–5.7 verification, 5.8 release with residual anomalies, 6 maintenance, 8.2.1 change control (configuration items change "only in response to an approved CHANGE REQUEST"; its Note 1 says approval must precede implementation), 9 problem resolution.
- **Cybersecurity (Section 524B)** guidance, reissued 3 Feb 2026: SBOM, vulnerability plan, independent penetration testing.

## EU AI Act and Cyber Resilience Act

- **AI Act** ([Reg. 2024/1689](https://eur-lex.europa.eu/eli/reg/2024/1689/oj/eng)), dates moved by the Digital Omnibus [Reg. 2026/1744](https://eur-lex.europa.eu/eli/reg/2026/1744/oj/eng): high-risk duties from 2 Dec 2027 (Annex III) and 2 Aug 2028 (Annex I). Relevant provider duties: Art. 9 risk management, Art. 11 and Annex IV technical documentation ([Annex IV](https://eur-lex.europa.eu/eli/reg/2024/1689/oj/eng#anx_IV) 2(g): "test logs and all test reports dated and signed by the responsible persons"), Art. 12 logging, Art. 14 oversight while in use, Art. 15 accuracy and robustness, Art. 17(1)(b)–(d) quality management including "examination, test and validation procedures", Art. 18 keep 10 years. Reg. 2026/1744 also amends Art. 11(1) (a simplified form for SMEs and SMCs), Art. 17(2) (proportionality; 17(1) unchanged) and Art. 72(3) (the post-market plan becomes part of the Annex IV documentation); it does not change Annex IV's text.
- **It regulates AI systems, not code written by AI.** Agent-written software is in scope only if the software is, or is part of, a high-risk AI system.
- **CRA** ([Reg. 2024/2847](https://eur-lex.europa.eu/eli/reg/2024/2847/oj/eng)) is the more relevant law for agent-written products: any product with digital elements on the EU market. Reporting from 11 Sep 2026, everything else from 11 Dec 2027. Art. 13 risk assessment across development; Annex I Part II vulnerability handling with an SBOM; Annex VII technical documentation including "reports of the tests carried out"; keep 10 years or the support period ([Art. 13(13)](https://eur-lex.europa.eu/eli/reg/2024/2847/oj/eng#013.013)). Annex VII point 6: "reports of the tests carried out to verify the conformity of the product"; Annex I Part II asks for "a software bill of materials" and "effective and regular tests and reviews of the security". The only amendment is Reg. 2025/327 (European Health Data Space), which replaced Art. 13(4) in Feb 2025. A claimed 2 Nov 2026 amendment does not exist; it may be Germany's national CRA law (20 Nov 2026) or the Commission's guidelines (17 Nov 2026), neither of which changes the Regulation.

## Insurers

- Tech E&O applications ask about written QA programs, change control with sign-off, peer review and testing before release ([Chubb](https://www.chubb.com/content/dam/chubb-sites/chubb-com/ca-en/business-insurance/integrity-by-chubb/documents/pdf/eo-application-integrity-by-chubb.pdf), [Hanover](https://sites.hanover.com/linec/docs/114-10150.pdf), [Great American](https://www.greatamericaninsurancegroup.com/docs/default-source/cyber-risk/technology-eo-questionnaire.pdf?sfvrsn=6b0459b1_6), [broker form](https://madinsuranceusa.com/wp-content/uploads/MAD_Technology_Errors_and_Omissions_Questionnaire.pdf): "Are source code changes peer reviewed, tested, documented, and approved before production deployment?").
- AI exclusions are spreading: Verisk/ISO optional GenAI exclusions from Jan 2026; RAND counted 112 AI exclusion forms from 60 insurers ([RAND](https://www.rand.org/content/dam/rand/pubs/research_reports/RRA5100/RRA5130-1/RAND_RRA5130-1.pdf)).
- Affirmative AI cover exists (Armilla at Lloyd's, AIUC-1 certification, Munich Re aiSure, Testudo), mostly for model or agent errors in operation. **No carrier product found that names defects in AI-written code as a covered peril**; that exposure sits in tech E&O.

## Standard formats used by the pack

- [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md); digest keys `gitCommit` and `gitTree` are defined in the [DigestSet spec](https://github.com/in-toto/attestation/blob/main/spec/v1/digest_set.md).
- [DSSE v1](https://github.com/secure-systems-lab/dsse/blob/master/protocol.md) with `payloadType` `application/vnd.in-toto+json`. The `keyid` is not authenticated, so `verify.py` checks against the key, never the id.
- [Test result v0.1](https://github.com/in-toto/attestation/blob/main/spec/predicates/test-result.md): `result`, `configuration`, `passedTests`, `warnedTests`, `failedTests`. It has no field for exit codes or logs, so the pack also carries a vibecheck run statement.
- [SLSA Provenance v1](https://slsa.dev/spec/v1.2/build-provenance), claiming no Build level. SLSA [Source levels](https://slsa.dev/spec/v1.2/source-requirements) can only be claimed by the code host.
