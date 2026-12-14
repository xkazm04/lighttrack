// Rendered from mcp/plan.json by `lt mcp new`. Per tool: a valid call, an upstream answer that
// satisfies the output schema, an invalid call, the credentials it needs, and its paging fields.

export interface Sample {
  args: Record<string, unknown>;
  upstream: unknown;
  invalid?: Record<string, unknown>;
  credentials: string[];
  paging?: { param: string; next: string };
}

export const ENV: Record<string, string> = {"PETSTORE_API_KEY":"test-credential"};

export const SAMPLES: Record<string, Sample> = {
  petstore_find_pets: { args: {}, upstream: {"items":[{"id":"example","name":"example","status":"available"}]}, invalid: {"not_an_argument":true}, credentials: ["PETSTORE_API_KEY"], paging: {"next":"next_cursor","param":"cursor"} },
  petstore_add_pet: { args: {"name":"example"}, upstream: {"id":"example","name":"example","status":"available"}, invalid: {"name":"example","not_an_argument":true}, credentials: ["PETSTORE_API_KEY"] },
  petstore_get_pet_by_id: { args: {"pet_id":"example"}, upstream: {"id":"example","name":"example","status":"available"}, invalid: {"not_an_argument":true,"pet_id":"example"}, credentials: ["PETSTORE_API_KEY"] },
  petstore_update_pet: { args: {"name":"example","pet_id":"example"}, upstream: {"id":"example","name":"example","status":"available"}, invalid: {"name":"example","not_an_argument":true,"pet_id":"example"}, credentials: ["PETSTORE_API_KEY"] },
  petstore_delete_pet: { args: {"pet_id":"example"}, upstream: {"ok":true}, invalid: {"not_an_argument":true,"pet_id":"example"}, credentials: ["PETSTORE_API_KEY"] },
  petstore_get_inventory: { args: {}, upstream: {}, invalid: {"not_an_argument":true}, credentials: ["PETSTORE_API_KEY"] },
  petstore_place_order: { args: {"pet_id":"example","quantity":1}, upstream: {"id":"example","pet_id":"example","quantity":1,"status":"placed"}, invalid: {"not_an_argument":true,"pet_id":"example","quantity":1}, credentials: ["PETSTORE_API_KEY"] },
  petstore_get_order_by_id: { args: {"order_id":"example"}, upstream: {"id":"example","pet_id":"example","quantity":1,"status":"placed"}, invalid: {"not_an_argument":true,"order_id":"example"}, credentials: ["PETSTORE_API_KEY"] },
};
