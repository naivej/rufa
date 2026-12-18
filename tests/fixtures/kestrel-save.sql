-- Reduced schema-51 handoff from tools.pyfa.saved_fit and the pinned
-- kestrel-insufficient-skills.eft. Preserve physical slots and pilot IDs.
INSERT INTO characters (ID, name, defaultLevel, secStatus) VALUES
    (1, 'All 5', 5, 0.0),
    (2, 'Rufa handoff pilot', 3, 0.0),
    (3, 'All 0', NULL, 0.0);
INSERT INTO characterSkills (characterID, itemID, _Skill__level) VALUES
    (2, 3319, 4), (2, 3321, 3);
INSERT INTO fits (ID, shipID, name, timestamp, characterID, booster, implantLocation, ignoreRestrictions)
    VALUES (1, 602, 'Four missiles with active tank', 1.0, 2, 0, 1, 0);
INSERT INTO modules (fitID, position, itemID, dummySlot, chargeID, state, projected) VALUES
    (1,  0, 12274, NULL, NULL, 0, 0),
    (1,  1,  2046, NULL, NULL, 0, 0),
    (1,  2,   439, NULL, NULL, 1, 0),
    (1,  3,   399, NULL, NULL, 1, 0),
    (1,  4,  1195, NULL, NULL, 0, 0),
    (1,  5,   377, NULL, NULL, 0, 0),
    (1,  6,   499, NULL,  210, 1, 0),
    (1,  7,   499, NULL,  210, 1, 0),
    (1,  8,   499, NULL,  210, 1, 0),
    (1,  9,   499, NULL,  210, 1, 0),
    (1, 10,  NULL,    4, NULL, 0, 0),
    (1, 11,  NULL,    4, NULL, 0, 0),
    (1, 12,  NULL,    4, NULL, 0, 0);
