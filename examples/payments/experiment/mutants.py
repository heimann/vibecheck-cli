#!/usr/bin/env python3
"""Breaks the payments app on purpose, one way at a time, runs `mix test`, and
says which tests noticed. Restores each file with git afterwards, so run it in
a clean checkout of the app's own repo (see README). Usage:
    python3 experiment/mutants.py [APP_DIR] [MUTANT ...]"""
import os, subprocess, sys, re
args = sys.argv[1:]
app = args.pop(0) if args and os.path.isdir(args[0]) else os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MUTANTS = {
 "no-refund-limit": ("lib/payments/refunds.ex", "charge.refunded_amount + amount <= charge.amount", "true"),
 "refund-limit-off-by-one": ("lib/payments/refunds.ex", "charge.refunded_amount + amount <= charge.amount", "charge.refunded_amount + amount <= charge.amount + 1"),
 "no-row-lock": ("lib/payments/refunds.ex", ', lock: "FOR UPDATE"', ""),
 "refund-in-usd": ("lib/payments/refunds.ex", 'Money.parse(params["amount"], charge.currency)', 'Money.parse(params["amount"], "USD")'),
 "no-replay": ("lib/payments/charges.ex", "case replay(merchant_id, idempotency_key, hash) do", "case :none do"),
 "replay-ignores-body": ("lib/payments/charges.ex", "%Charge{request_hash: ^hash} = charge", "%Charge{} = charge"),
 "no-unique-retry": ("lib/payments/charges.ex", "Keyword.has_key?(errors, :idempotency_key) -> replay(merchant_id, key, hash)", "Keyword.has_key?(errors, :idempotency_key) -> {:error, :idempotency_conflict}"),
 "skip-balance-cache": ("lib/payments/ledger.ex", "inc: [balance: amount],", "inc: [balance: 0],"),
 "lost-update-refunded": ("lib/payments/refunds.ex", "inc: [refunded_amount: amount]", "set: [refunded_amount: charge.refunded_amount + amount]"),
 "controller-drops-key": ("lib/payments_web/controllers/payments_controller.ex", "case Charges.create(String.to_integer(merchant_id), params, key) do", "case Charges.create(String.to_integer(merchant_id), params) do"),
 "refund-no-refunded-amount": ("lib/payments/refunds.ex", "inc: [refunded_amount: amount]", "inc: [refunded_amount: 0]"),
}
names = args or list(MUTANTS)
for name in names:
    path, old, new = MUTANTS[name]
    src = open(f"{app}/{path}").read()
    assert src.count(old) == 1, (name, src.count(old))
    open(f"{app}/{path}", "w").write(src.replace(old, new))
    try:
        out = subprocess.run(["mix", "test"], cwd=app, capture_output=True, text=True, timeout=600).stdout
        failed = sorted(set(re.findall(r"\) test (.+?) \((Payments[\w.]+)\)", out)))
        summary = re.findall(r"\d+ tests?, \d+ failures?", out)
        print(f"{name}: {summary[-1] if summary else 'NO SUMMARY'}")
        for t, m in failed: print(f"    {m.split('.')[-1]}: {t}")
    finally:
        subprocess.run(["git", "checkout", "--", path], cwd=app)
