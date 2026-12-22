cases=[
 ('status = code','status = false','block assignment mismatch'),
 ('if (code == 409)','if (code == "x")','block comparison operands differ'),
 ('status = code','status = missing','block unbound local'),
 ('status = code','println(code)','block unsupported statement'),
 ('status = code','status = code\n            } catch (err) { println("no") }\n            try { status = code','block requires explicit empty catch'),
 ('if (code == 409)','if (code)','block non-bool guard'),
 ('title.clone(), request_id.clone()','title, request_id.clone()','pg use after parameter move'),
 ('code = 200','code = "bad"','block assignment mismatch'),
 ('if (row.rows() == 0)','if (row.rows() == "0")','block comparison operands differ')]
