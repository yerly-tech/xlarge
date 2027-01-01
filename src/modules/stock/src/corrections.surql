    LET $books_corrections = SELECT move.books_kind AS kind,
        'stock_move:' + record::id(move) AS original,
        IF move.books_kind = NONE AND reason = 'issue' AND reference != NONE THEN {
            LET $delivery_code = reference;
            LET $delivery_day = moved_on;
            (SELECT VALUE 'delivery:' + record::id(id) FROM stock_delivery
             WHERE code = $delivery_code AND (sales_order.company ?? company:the) = $move_company
             AND shipped_on = $delivery_day LIMIT 1)[0];
        } ELSE NONE END AS delivery,
        'stock_revision:' + record::id(revised_by) + ':' + record::id(move) AS document,
        math::abs(value) - math::abs(previous_value) AS amount,
        moved_on AS day, reference ?? product.sku AS reference, move.books_partner AS partner,
        record::id(company) AS company,
        [{product: record::id(product), sku: product.sku, name: product.name,
          qty: '0', cost: <string>(0dec - math::abs(previous_value))},
         {product: record::id(product), sku: product.sku, name: product.name,
          qty: '0', cost: <string>math::abs(value)}] AS lines
        FROM stock_move_cost WHERE revised_by = $trigger AND company = $move_company
            AND previous_value != NONE AND previous_value != value;
    LET $covered = SELECT 'delivery.cost' AS kind,
        'stock_revision:' + record::id(revised_by) + ':cover:' + record::id(move) AS document,
        cover_change AS amount, moved_on AS day, product.sku AS reference,
        record::id(company) AS company,
        [{product: record::id(product), sku: product.sku, name: product.name,
          qty: '0', cost: <string>cover_change}] AS lines
        FROM stock_move_cost WHERE revised_by = $trigger AND company = $move_company
            AND cover_change != 0dec;
    LET $books_corrections = array::concat($books_corrections, $covered);
