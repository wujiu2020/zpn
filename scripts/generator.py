import json
import random

addresses = [
    "zpn1vhga9q5h9v8ndjnmsle7n39sz3xu88ala72ngrzhm0vh2m07sgzqudledj",
    "zpn19327zm5canp0sly7pulqn4hff0v3gkquvwkh0a0v4s300h9rdyqssc8n6j",
    "zpn1njkr4ff0dyml3yxu750je9gahh7669w6m6dwneqwr9ar584fkg9qst8qtm",
    "zpn1c43tuh7eufqcwm6x23y8qp9rrgykvp3fwqlxa9fxzsrc2m7965gq8ue6zh"
]

amount = 10_000_000_000_000 # 最小值

bonded_balances = {
    addr: [addr, addr, amount]
    for addr in addresses
}

min_random = 10
max_random = 15

members = {
    addr: [amount, True, random.randint(min_random, max_random)]
    for addr in addresses
}

balance = (1_000_000_000_000_000 - 4 * 10_000_000_000_000) // 4

public_balances = {
    addr: balance
    for addr in addresses
}

genesis = { "genesis_private_key": "APrivateKey1zkpJk6Lmp9mNfVYhnMsbAXSZMLxP4cqtQH26B3yBVUv2BwA", "members": members, "bonded_balances": bonded_balances, "public_balances":public_balances }

print(json.dumps(genesis))

with open("genesis.json", "w") as f:
    json.dump(genesis, f, indent=4)

print("✅ generated json file: genesis.json")
