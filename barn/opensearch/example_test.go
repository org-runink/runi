// SPDX-License-Identifier: Apache-2.0

package opensearch_test

import (
	"context"
	"log"
	"os"
	"time"

	"github.com/org-runink/runi/barn"
	"github.com/org-runink/runi/barn/opensearch"
)

// Keep an OpenSearch index in step with a Barn table. The cursor lives in a
// second Barn table, so a restart resumes where the last pass stopped.
func Example() {
	ctx := context.Background()

	// st is the object store your tables live on (an S3-compatible adapter
	// in production; barn.NewMemStore here).
	st := barn.NewMemStore()
	orders, err := barn.Open(st, "acme", "orders")
	if err != nil {
		log.Fatal(err)
	}
	state, err := barn.Open(st, "acme", "indexer-state")
	if err != nil {
		log.Fatal(err)
	}

	ix, err := opensearch.New(opensearch.Config{
		Endpoints: []string{"https://search.example.internal:9200"},
		Index:     "orders",
		Auth:      opensearch.Auth{APIKey: os.Getenv("OPENSEARCH_API_KEY")},
	})
	if err != nil {
		log.Fatal(err)
	}
	if err := ix.EnsureIndex(ctx, nil); err != nil {
		log.Fatal(err)
	}

	cur := opensearch.TableCursor{Table: state, Key: "opensearch/orders"}
	err = ix.Run(ctx, orders, "", cur, 5*time.Second, func(r opensearch.Report, err error) {
		if err != nil {
			log.Printf("index pass failed (will retry): %v", err)
			return
		}
		log.Printf("indexed %d, deleted %d, up to version %d", r.Indexed, r.Deleted, r.To)
	})
	log.Print(err) // only a cancelled context ends Run
}

// One pass, for a job that runs on a schedule and keeps its own cursor.
func ExampleIndexer_Sync() {
	ctx := context.Background()
	orders, _ := barn.Open(barn.NewMemStore(), "acme", "orders")
	ix, _ := opensearch.New(opensearch.Config{Endpoints: []string{"http://localhost:9200"}, Index: "orders"})

	snap, err := orders.Latest(ctx)
	if err != nil {
		log.Fatal(err)
	}
	after := int64(0) // load your saved cursor here
	rep, err := ix.Sync(ctx, snap, "", after)
	if err != nil {
		log.Fatal(err) // the cursor must not advance
	}
	after = rep.To // save it
	_ = after
}
