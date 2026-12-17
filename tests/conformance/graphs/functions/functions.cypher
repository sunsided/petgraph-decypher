CREATE (alice:Person:Admin {name: 'Alice', age: 33, tags: ['a', 'b']}),
       (bob:Person {name: 'Bob', age: 44}),
       (carol:Person {name: 'Carol'}),
       (alice)-[:KNOWS {since: 2020}]->(bob),
       (bob)-[:KNOWS]->(carol),
       (carol)-[:LIKES {weight: 0.5}]->(alice),
       (bob)-[:SELF]->(bob)
