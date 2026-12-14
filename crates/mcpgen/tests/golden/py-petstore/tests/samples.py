"""Rendered from mcp/plan.json by `lt mcp new`. Per tool: a valid call, an upstream answer that
satisfies the output schema, an invalid call, the credentials it needs, and its paging fields."""

ENV = {
    "PETSTORE_API_KEY": "test-credential",
}

SAMPLES = {
    "petstore_add_pet": {
        "args": {
            "name": "example",
        },
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "name": "example",
            "not_an_argument": True,
        },
        "upstream": {
            "id": "example",
            "name": "example",
            "status": "available",
        },
    },
    "petstore_delete_pet": {
        "args": {
            "pet_id": "example",
        },
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "not_an_argument": True,
            "pet_id": "example",
        },
        "upstream": {
            "ok": True,
        },
    },
    "petstore_find_pets": {
        "args": {},
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "not_an_argument": True,
        },
        "paging": {
            "next": "next_cursor",
            "param": "cursor",
        },
        "upstream": {
            "items": [
                {
                    "id": "example",
                    "name": "example",
                    "status": "available",
                },
            ],
        },
    },
    "petstore_get_inventory": {
        "args": {},
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "not_an_argument": True,
        },
        "upstream": {},
    },
    "petstore_get_order_by_id": {
        "args": {
            "order_id": "example",
        },
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "not_an_argument": True,
            "order_id": "example",
        },
        "upstream": {
            "id": "example",
            "pet_id": "example",
            "quantity": 1,
            "status": "placed",
        },
    },
    "petstore_get_pet_by_id": {
        "args": {
            "pet_id": "example",
        },
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "not_an_argument": True,
            "pet_id": "example",
        },
        "upstream": {
            "id": "example",
            "name": "example",
            "status": "available",
        },
    },
    "petstore_place_order": {
        "args": {
            "pet_id": "example",
            "quantity": 1,
        },
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "not_an_argument": True,
            "pet_id": "example",
            "quantity": 1,
        },
        "upstream": {
            "id": "example",
            "pet_id": "example",
            "quantity": 1,
            "status": "placed",
        },
    },
    "petstore_update_pet": {
        "args": {
            "name": "example",
            "pet_id": "example",
        },
        "credentials": ["PETSTORE_API_KEY"],
        "invalid": {
            "name": "example",
            "not_an_argument": True,
            "pet_id": "example",
        },
        "upstream": {
            "id": "example",
            "name": "example",
            "status": "available",
        },
    },
}
