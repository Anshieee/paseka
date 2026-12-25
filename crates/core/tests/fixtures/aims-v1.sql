-- A goals' store (`aims.sqlite`) of schema version 1 with a goal in each state. Synthetic data only.
CREATE TABLE aim (
  id INTEGER PRIMARY KEY,
  gist TEXT NOT NULL,
  done_when TEXT NOT NULL,
  step TEXT,
  step_owner TEXT CHECK (step_owner IN ('owner', 'agent', 'third_party')),
  due TEXT,
  links TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('open', 'draft', 'looks_done', 'done', 'rejected')),
  revision INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  CHECK ((step IS NULL) = (step_owner IS NULL))
);
CREATE TABLE entry (
  id INTEGER PRIMARY KEY,
  aim_id INTEGER NOT NULL REFERENCES aim(id),
  at INTEGER NOT NULL,
  text TEXT NOT NULL,
  source TEXT NOT NULL CHECK (source != '')
);
CREATE INDEX entry_aim ON entry (aim_id, id);
CREATE TABLE revision (
  aim_id INTEGER NOT NULL REFERENCES aim(id),
  revision INTEGER NOT NULL,
  at INTEGER NOT NULL,
  change TEXT NOT NULL,
  previous TEXT NOT NULL,
  reason TEXT NOT NULL,
  source TEXT,
  actor TEXT CHECK (actor IN ('owner', 'agent')),
  CHECK ((source IS NULL) != (actor IS NULL)),
  PRIMARY KEY (aim_id, revision)
);
INSERT INTO aim VALUES
  (1, 'a synthetic visa is issued', 'the consulate confirms it', 'send the synthetic form',
   'owner', '2030-03-18', '["mail:message:<1@example.test>"]', 'open', 2, 1900000000),
  (2, 'a synthetic gym is joined', 'the card arrives', NULL, NULL, NULL, '[]', 'draft', 1,
   1900000060),
  (3, 'a synthetic car is repaired', 'the garage confirms it', 'the garage calls', 'third_party',
   NULL, '[]', 'looks_done', 2, 1900000120),
  (4, 'a synthetic loan is repaid', 'the bank confirms it', 'read the letter', 'agent',
   '2030-03-20', '["mail:message:<4@example.test>","chat:owner:4"]', 'done', 2, 1900000180),
  (5, 'a synthetic boat is sold', 'the buyer pays', NULL, NULL, NULL, '[]', 'rejected', 2,
   1900000240);
INSERT INTO entry VALUES
  (1, 1, 1900000300, 'the consulate wrote', 'mail:message:<1@example.test>'),
  (2, 4, 1900000360, 'the bank wrote', 'mail:message:<4@example.test>'),
  (5, 1, 1900000420, 'the user sent the form', 'chat:owner:1'),
  (6, 3, 1900000480, 'an invoice arrived', 'mail:message:<3@example.test>'),
  (7, 4, 1900000540, 'the loan is closed', 'mail:message:<5@example.test>');
INSERT INTO revision VALUES
  (1, 1, 1900000000, 'created', 'null', 'the user set it', NULL, 'owner'),
  (1, 2, 1900000310, 'due', 'null', 'the letter names a day', 'mail:message:<1@example.test>',
   NULL),
  (2, 1, 1900000060, 'created', 'null', 'found in a letter', NULL, 'agent'),
  (3, 1, 1900000120, 'created', 'null', 'the user set it', NULL, 'owner'),
  (3, 2, 1900000490, 'state', '"open"', 'an invoice', 'mail:message:<3@example.test>', NULL),
  (4, 1, 1900000180, 'created', 'null', 'the user set it', NULL, 'owner'),
  (4, 2, 1900000550, 'state', '"open"', 'the bank confirms it', 'mail:message:<5@example.test>',
   NULL),
  (5, 1, 1900000240, 'created', 'null', 'found in a letter', NULL, 'agent'),
  (5, 2, 1900000600, 'state', '"draft"', 'the user said no', NULL, 'owner');
PRAGMA user_version = 1;
