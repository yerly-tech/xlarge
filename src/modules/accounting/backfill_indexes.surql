-- Each ordinary base needs one mirror. Keep both counts in the same
-- transaction as the entry, even for writers that know only one book.
DEFINE INDEX OVERWRITE journal_bases ON journal_entry COUNT
    WHERE base = NONE AND source != 'adjustment'
      AND (reverses = NONE OR reverses.source != 'adjustment');
DEFINE INDEX OVERWRITE journal_mirrors ON journal_entry COUNT
    WHERE base != NONE AND base.source != 'adjustment'
      AND (base.reverses = NONE OR base.reverses.source != 'adjustment');
