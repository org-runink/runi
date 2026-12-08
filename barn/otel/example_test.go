// SPDX-License-Identifier: Apache-2.0

package barnotel_test

import (
	"context"
	"log"

	"github.com/org-runink/runi/barn"
	barnotel "github.com/org-runink/runi/barn/otel"
)

// Instrument both layers: the store (every object-store request, and commit
// conflicts) and the table (Put, Get, Compact and the rest). Providers default
// to the global ones, so configure the OpenTelemetry SDK as you normally do.
func Example() {
	ctx := context.Background()

	var st barn.Store = barn.NewMemStore() // your object-store adapter
	st, err := barnotel.WrapStore(st)
	if err != nil {
		log.Fatal(err)
	}
	raw, err := barn.Open(st, "acme", "orders")
	if err != nil {
		log.Fatal(err)
	}
	orders, err := barnotel.WrapTable(raw)
	if err != nil {
		log.Fatal(err)
	}

	// The table span is the parent of the store spans it causes.
	if _, err := orders.Put(ctx, barn.Row{Key: "o-1", Payload: []byte(`{"total":10}`)}); err != nil {
		log.Fatal(err)
	}
}
