"use strict";var Ae=Object.create;var j=Object.defineProperty;var Te=Object.getOwnPropertyDescriptor;var Se=Object.getOwnPropertyNames;var Re=Object.getPrototypeOf,Ie=Object.prototype.hasOwnProperty;var oe=e=>{throw TypeError(e)};var Ne=(e,t)=>{for(var n in t)j(e,n,{get:t[n],enumerable:!0})},ue=(e,t,n,i)=>{if(t&&typeof t=="object"||typeof t=="function")for(let r of Se(t))!Ie.call(e,r)&&r!==n&&j(e,r,{get:()=>t[r],enumerable:!(i=Te(t,r))||i.enumerable});return e};var ce=(e,t,n)=>(n=e!=null?Ae(Re(e)):{},ue(t||!e||!e.__esModule?j(n,"default",{value:e,enumerable:!0}):n,e)),ve=e=>ue(j({},"__esModule",{value:!0}),e);var te=(e,t,n)=>t.has(e)||oe("Cannot "+n);var o=(e,t,n)=>(te(e,t,"read from private field"),n?n.call(e):t.get(e)),M=(e,t,n)=>t.has(e)?oe("Cannot add the same private member more than once"):t instanceof WeakSet?t.add(e):t.set(e,n),I=(e,t,n,i)=>(te(e,t,"write to private field"),i?i.call(e,n):t.set(e,n),n),v=(e,t,n)=>(te(e,t,"access private method"),n);var ne=(e,t,n,i)=>({set _(r){I(e,t,r,n)},get _(){return o(e,t,i)}});var Ct={};Ne(Ct,{live:()=>Nt});module.exports=ve(Ct);function k(e){let t=e.length;for(let n=e.length-1;n>=0;n--){let i=e.charCodeAt(n);i>127&&i<=2047?t++:i>2047&&i<=65535&&(t+=2),i>=56320&&i<=57343&&n--}return t}var A,E,x,H,V,R,Q,P,le,U=class{constructor(t=256){this.size=t;M(this,R);M(this,A);M(this,E,5);M(this,x,!1);M(this,H,new TextEncoder);M(this,V,0);I(this,A,v(this,R,Q).call(this,t))}addInt32(t){return v(this,R,P).call(this,4),o(this,A).setInt32(o(this,E),t,o(this,x)),I(this,E,o(this,E)+4),this}addInt16(t){return v(this,R,P).call(this,2),o(this,A).setInt16(o(this,E),t,o(this,x)),I(this,E,o(this,E)+2),this}addUint16(t){return v(this,R,P).call(this,2),o(this,A).setUint16(o(this,E),t,o(this,x)),I(this,E,o(this,E)+2),this}addCString(t){return t&&this.addString(t),v(this,R,P).call(this,1),o(this,A).setUint8(o(this,E),0),ne(this,E)._++,this}addString(t=""){let n=k(t);return v(this,R,P).call(this,n),o(this,H).encodeInto(t,new Uint8Array(o(this,A).buffer,o(this,E))),I(this,E,o(this,E)+n),this}add(t){return v(this,R,P).call(this,t.byteLength),new Uint8Array(o(this,A).buffer).set(new Uint8Array(t),o(this,E)),I(this,E,o(this,E)+t.byteLength),this}flush(t){let n=v(this,R,le).call(this,t);return I(this,E,5),I(this,A,v(this,R,Q).call(this,this.size)),new Uint8Array(n)}};A=new WeakMap,E=new WeakMap,x=new WeakMap,H=new WeakMap,V=new WeakMap,R=new WeakSet,Q=function(t){return new DataView(new ArrayBuffer(t))},P=function(t){if(o(this,A).byteLength-o(this,E)<t){let i=o(this,A).buffer,r=i.byteLength+(i.byteLength>>1)+t;I(this,A,v(this,R,Q).call(this,r)),new Uint8Array(o(this,A).buffer).set(new Uint8Array(i))}},le=function(t){if(t){o(this,A).setUint8(o(this,V),t);let n=o(this,E)-(o(this,V)+1);o(this,A).setInt32(o(this,V)+1,n,o(this,x))}return o(this,A).buffer.slice(t?0:5,o(this,E))};var b=new U,Ce=e=>{b.addInt16(3).addInt16(0);for(let i of Object.keys(e))b.addCString(i).addCString(e[i]);b.addCString("client_encoding").addCString("UTF8");let t=b.addCString("").flush(),n=t.byteLength+4;return new U().addInt32(n).add(t).flush()},Le=()=>{let e=new DataView(new ArrayBuffer(8));return e.setInt32(0,8,!1),e.setInt32(4,80877103,!1),new Uint8Array(e.buffer)},De=e=>b.addCString(e).flush(112),Oe=(e,t)=>(b.addCString(e).addInt32(k(t)).addString(t),b.flush(112)),Me=e=>b.addString(e).flush(112),Be=e=>b.addCString(e).flush(81),$e=[],Pe=e=>{let t=e.name??"";t.length>63&&(console.error("Warning! Postgres only supports 63 characters for query names."),console.error("You supplied %s (%s)",t,t.length),console.error("This can cause conflicts and silent errors executing queries"));let n=b.addCString(t).addCString(e.text).addInt16(e.types?.length??0);return e.types?.forEach(i=>n.addInt32(i)),b.flush(80)},q=new U;var xe=(e,t)=>{for(let n=0;n<e.length;n++){let i=t?t(e[n],n):e[n];if(i===null)b.addInt16(0),q.addInt32(-1);else if(i instanceof ArrayBuffer||ArrayBuffer.isView(i)){let r=ArrayBuffer.isView(i)?i.buffer.slice(i.byteOffset,i.byteOffset+i.byteLength):i;b.addInt16(1),q.addInt32(r.byteLength),q.add(r)}else b.addInt16(0),q.addInt32(k(i)),q.addString(i)}},Ue=(e={})=>{let t=e.portal??"",n=e.statement??"",i=e.binary??!1,r=e.values??$e,a=r.length;return b.addCString(t).addCString(n),b.addUint16(a),xe(r,e.valueMapper),b.addUint16(a),b.add(q.flush()),b.addInt16(i?1:0),b.flush(66)},Fe=new Uint8Array([69,0,0,0,9,0,0,0,0,0]),ke=e=>{if(!e||!e.portal&&!e.rows)return Fe;let t=e.portal??"",n=e.rows??0,i=k(t),r=4+i+1+4,a=new DataView(new ArrayBuffer(1+r));return a.setUint8(0,69),a.setInt32(1,r,!1),new TextEncoder().encodeInto(t,new Uint8Array(a.buffer,5)),a.setUint8(i+5,0),a.setUint32(a.byteLength-4,n,!1),new Uint8Array(a.buffer)},Ve=(e,t)=>{let n=new DataView(new ArrayBuffer(16));return n.setInt32(0,16,!1),n.setInt16(4,1234,!1),n.setInt16(6,5678,!1),n.setInt32(8,e,!1),n.setInt32(12,t,!1),new Uint8Array(n.buffer)},re=(e,t)=>{let n=new U;return n.addCString(t),n.flush(e)},qe=b.addCString("P").flush(68),Ge=b.addCString("S").flush(68),We=e=>e.name?re(68,`${e.type}${e.name??""}`):e.type==="P"?qe:Ge,je=e=>{let t=`${e.type}${e.name??""}`;return re(67,t)},Qe=e=>b.add(e).flush(100),He=e=>re(102,e),X=e=>new Uint8Array([e,0,0,0,4]),Xe=X(72),ze=X(83),Je=X(88),Ye=X(99),G={startup:Ce,password:De,requestSsl:Le,sendSASLInitialResponseMessage:Oe,sendSCRAMClientFinalMessage:Me,query:Be,parse:Pe,bind:Ue,execute:ke,describe:We,close:je,flush:()=>Xe,sync:()=>ze,end:()=>Je,copyData:Qe,copyDone:()=>Ye,copyFail:He,cancel:Ve};var Wt=new ArrayBuffer(0);var Ze=1,et=4,Dn=Ze+et,On=new ArrayBuffer(0);var tt=globalThis.JSON.parse,nt=globalThis.JSON.stringify,de=16,pe=17;var fe=20,rt=21,it=23;var z=25,st=26;var me=114;var at=700,ot=701;var ut=1042,ct=1043,lt=1082;var dt=1114,ye=1184;var pt=3802;var ft={string:{to:z,from:[z,ct,ut],serialize:e=>e instanceof Date?e.toISOString():e.toString(),parse:e=>e},number:{to:0,from:[rt,it,st,at,ot],serialize:e=>e.toString(),parse:e=>+e},bigint:{to:fe,from:[fe],serialize:e=>e.toString(),parse:e=>{let t=BigInt(e);return t<Number.MIN_SAFE_INTEGER||t>Number.MAX_SAFE_INTEGER?t:Number(t)}},json:{to:me,from:[me,pt],serialize:e=>typeof e=="string"?e:nt(e,(t,n)=>typeof n=="bigint"?n.toString():n),parse:e=>tt(e)},boolean:{to:de,from:[de],serialize:e=>{if(typeof e=="boolean")return e?"t":"f";if(typeof e=="number"){if(e===1)return"t";if(e===0)return"f"}else if(typeof e=="string"){let t=e.trim().toLowerCase();if(["true","t","yes","y","on","1"].includes(t))return"t";if(["false","f","no","n","off","0"].includes(t))return"f"}throw new Error("Invalid input for boolean type")},parse:e=>e==="t"},date:{to:ye,from:[lt,dt,ye],serialize:e=>{if(typeof e=="string")return e;if(e===1/0)return"infinity";if(e===-1/0)return"-infinity";if(typeof e=="number")return new Date(e).toISOString();if(e instanceof Date)return e.toISOString();throw new Error("Invalid input for date type")},parse:e=>e==="infinity"?1/0:e==="-infinity"?-1/0:new Date(e)},bytea:{to:pe,from:[pe],serialize:e=>{if(!(e instanceof Uint8Array))throw new Error("Invalid input for bytea type");return"\\x"+Array.from(e).map(t=>t.toString(16).padStart(2,"0")).join("")},parse:e=>{let t=e.slice(2);return Uint8Array.from({length:t.length/2},(n,i)=>parseInt(t.substring(i*2,(i+1)*2),16))}}},he=mt(ft),Vn=he.parsers,qn=he.serializers;function mt(e){return Object.keys(e).reduce(({parsers:t,serializers:n},i)=>{let{to:r,from:a,serialize:s,parse:m}=e[i];return n[r]=s,n[i]=s,t[i]=m,Array.isArray(a)?a.forEach(l=>{t[l]=m,n[l]=s}):(t[a]=m,n[a]=s),{parsers:t,serializers:n}},{parsers:{},serializers:{}})}function ge(e){let t=e.find(n=>n.name==="parameterDescription");return t?t.dataTypeIDs:[]}async function ie(e,t,n,i){if(!n||n.length===0)return t;i=i??e;let r=[];try{await e.execProtocol(G.parse({text:t}),{syncToFs:!1}),r.push(...(await e.execProtocol(G.describe({type:"S"}),{syncToFs:!1})).messages)}finally{r.push(...(await e.execProtocol(G.sync(),{syncToFs:!1})).messages)}let a=ge(r),s=t.replace(/\$([0-9]+)/g,(l,d)=>"%"+d+"$L");return(await i.query(`SELECT format($1, ${n.map((l,d)=>`$${d+2}`).join(", ")}) as query`,[s,...n],{paramTypes:[z,...a]})).rows[0].query}function se(e){let t,n=!1,i=async()=>{if(!t){n=!1;return}n=!0;let{args:r,resolve:a,reject:s}=t;t=void 0;try{let m=await e(...r);a(m)}catch(m){s(m)}finally{i()}};return async(...r)=>{t&&t.resolve(void 0);let a=new Promise((s,m)=>{t={args:r,resolve:s,reject:m}});return n||i(),a}}var yt=Object.defineProperty,ht=(e,t)=>{for(var n in t)yt(e,n,{get:t[n],enumerable:!0})},Y={};ht(Y,{IN_NODE:()=>K,WASM_PREFIX:()=>bt,copyDir:()=>_e,getFsBundle:()=>wt,instantiateWasm:()=>Et,pathExists:()=>St,pgliteProc:()=>_t,rmdirRecursive:()=>be,startArtifactDownload:()=>ae,toPostgresName:()=>Tt,uuid:()=>At});function gt(){let e=process.type;return e==="renderer"||e==="worker"||e==="service-worker"}var K=typeof process=="object"&&typeof process.versions=="object"&&typeof process.versions.node=="string"&&!gt(),bt="/pglite",_t=globalThis&&typeof globalThis.process<"u"?globalThis.process:{exitCode:void 0},W=new Map;async function ae(e){K||W.has(e.toString())||W.set(e.toString(),fetch(e))}var J=new Map;async function Et(e,t){if(typeof t!="function")return{instance:await WebAssembly.instantiate(t,e),module:t};let n=t();if(J.has(n.toString())){let i=J.get(n.toString());return{instance:await WebAssembly.instantiate(i,e),module:i}}if(K){let i=await(await import("fs/promises")).readFile(n),{module:r,instance:a}=await WebAssembly.instantiate(i,e);return J.set(n.toString(),r),{instance:a,module:r}}else{W.has(n.toString())||ae(n);let i=await W.get(n.toString()),{module:r,instance:a}=await WebAssembly.instantiateStreaming(i.clone(),e);return J.set(n.toString(),r),{instance:a,module:r}}}async function wt(e){return K?(await(await import("fs/promises")).readFile(e)).buffer:(ae(e),(await W.get(e.toString())).clone().arrayBuffer())}var At=()=>{if(globalThis.crypto?.randomUUID)return globalThis.crypto.randomUUID();let e=new Uint8Array(16);if(globalThis.crypto?.getRandomValues)globalThis.crypto.getRandomValues(e);else for(let n=0;n<e.length;n++)e[n]=Math.floor(Math.random()*256);e[6]=e[6]&15|64,e[8]=e[8]&63|128;let t=[];return e.forEach(n=>{t.push(n.toString(16).padStart(2,"0"))}),t.slice(0,4).join("")+"-"+t.slice(4,6).join("")+"-"+t.slice(6,8).join("")+"-"+t.slice(8,10).join("")+"-"+t.slice(10).join("")};function Tt(e){let t;return e.startsWith('"')&&e.endsWith('"')?t=e.substring(1,e.length-1):t=e.toLowerCase(),t}function be(e,t){try{let n=e.readdir(t).filter(i=>i!=="."&&i!=="..");for(let i of n){let r=t+"/"+i;try{e.readdir(r),be(e,r)}catch{e.unlink(r)}}e.rmdir(t)}catch{try{e.unlink(t)}catch{}}}function St(e,t){try{return e.stat(t),!0}catch(n){if(n.name==="ErrnoError"&&n.errno===44)return!1;throw n}}function _e(e,t,n,i=!0){let r=e.stat(t);if(!e.isDir(r.mode))throw new Error(`copyDir: '${t}' is not a directory`);e.mkdirTree(n,r.mode);for(let a of e.readdir(t)){if(a==="."||a==="..")continue;let s=`${t}/${a}`,m=`${n}/${a}`,l=e.lstat(s);if(e.isDir(l.mode))i&&_e(e,s,m,!0);else if(e.isLink(l.mode)){try{e.unlink(m)}catch{}e.symlink(e.readlink(s),m)}else e.isFile(l.mode)&&(e.writeFile(m,e.readFile(s),{mode:l.mode,canOwn:!0}),e.utime(m,l.atime.getTime(),l.mtime.getTime()))}e.utime(n,r.atime.getTime(),r.mtime.getTime())}var Rt=5,It=async(e,t)=>{let n=new Set,i={async query(r,a,s){let m,l,d;if(typeof r!="string"&&(m=r.signal,a=r.params,s=r.callback,l=r.offset,d=r.limit,r=r.query),l===void 0!=(d===void 0))throw new Error("offset and limit must be provided together");let u=l!==void 0&&d!==void 0,S;if(u&&(typeof l!="number"||isNaN(l)||typeof d!="number"||isNaN(d)))throw new Error("offset and limit must be numbers");let _=s?[s]:[],h=Y.uuid().replace(/-/g,""),D=!1,N,B,F=async()=>{await e.transaction(async c=>{let f=a&&a.length>0?await ie(e,r,a,c):r;await c.exec(`CREATE OR REPLACE TEMP VIEW live_query_${h}_view AS ${f}`);let w=await Ee(c,`live_query_${h}_view`);await we(c,w,n),u?(await c.exec(`
              PREPARE live_query_${h}_get(int, int) AS
              SELECT * FROM live_query_${h}_view
              LIMIT $1 OFFSET $2;
            `),await c.exec(`
              PREPARE live_query_${h}_get_total_count AS
              SELECT COUNT(*) FROM live_query_${h}_view;
            `),S=(await c.query(`EXECUTE live_query_${h}_get_total_count;`)).rows[0].count,N={...await c.query(`EXECUTE live_query_${h}_get(${d}, ${l});`),offset:l,limit:d,totalCount:S}):(await c.exec(`
              PREPARE live_query_${h}_get AS
              SELECT * FROM live_query_${h}_view;
            `),N=await c.query(`EXECUTE live_query_${h}_get;`)),B=await Promise.all(w.map(T=>c.listen(`"table_change__${T.schema_oid}__${T.table_oid}"`,async()=>{L()})))})};await F();let L=se(async({offset:c,limit:f}={})=>{if(!u&&(c!==void 0||f!==void 0))throw new Error("offset and limit cannot be provided for non-windowed queries");if(c&&(typeof c!="number"||isNaN(c))||f&&(typeof f!="number"||isNaN(f)))throw new Error("offset and limit must be numbers");l=c??l,d=f??d;let w=async(T=0)=>{if(_.length!==0){try{u?N={...await e.query(`EXECUTE live_query_${h}_get(${d}, ${l});`),offset:l,limit:d,totalCount:S}:N=await e.query(`EXECUTE live_query_${h}_get;`)}catch(g){let p=g.message;if(p.startsWith(`prepared statement "live_query_${h}`)&&p.endsWith("does not exist")){if(T>Rt)throw g;await F(),w(T+1)}else throw g}if(Z(_,N),u){let g=(await e.query(`EXECUTE live_query_${h}_get_total_count;`)).rows[0].count;g!==S&&(S=g,L())}}};await w()}),O=c=>{if(D)throw new Error("Live query is no longer active and cannot be subscribed to");_.push(c)},y=async c=>{c?_=_.filter(f=>f!==c):_=[],_.length===0&&!D&&(D=!0,await e.transaction(async f=>{await Promise.all(B.map(w=>w(f))),await f.exec(`
              DROP VIEW IF EXISTS live_query_${h}_view;
              DEALLOCATE live_query_${h}_get;
              ${u?`DEALLOCATE live_query_${h}_get_total_count;`:""}
            `)}))};return m?.aborted?await y():m?.addEventListener("abort",()=>{y()},{once:!0}),Z(_,N),{initialResults:N,subscribe:O,unsubscribe:y,refresh:L}},async changes(r,a,s,m){let l;if(typeof r!="string"&&(l=r.signal,a=r.params,s=r.key,m=r.callback,r=r.query),!s)throw new Error("key is required for changes queries");let d=m?[m]:[],u=Y.uuid().replace(/-/g,""),S=!1,_=1,h,D,N=async()=>{await e.transaction(async y=>{let c=await ie(e,r,a,y);await y.query(`CREATE OR REPLACE TEMP VIEW live_query_${u}_view AS ${c}`);let f=await Ee(y,`live_query_${u}_view`);await we(y,f,n);let w=[...(await y.query(`
                SELECT column_name, data_type, udt_name
                FROM information_schema.columns 
                WHERE table_name = 'live_query_${u}_view'
              `)).rows,{column_name:"__after__",data_type:"integer"}];await y.exec(`
            CREATE TEMP TABLE live_query_${u}_state1 (LIKE live_query_${u}_view INCLUDING ALL);
            CREATE TEMP TABLE live_query_${u}_state2 (LIKE live_query_${u}_view INCLUDING ALL);
          `);for(let T of[1,2]){let g=T===1?2:1;await y.exec(`
              PREPARE live_query_${u}_diff${T} AS
              WITH
                prev AS (SELECT LAG("${s}") OVER () as __after__, * FROM live_query_${u}_state${g}),
                curr AS (SELECT LAG("${s}") OVER () as __after__, * FROM live_query_${u}_state${T}),
                data_diff AS (
                  -- INSERT operations: Include all columns
                  SELECT 
                    'INSERT' AS __op__,
                    ${w.map(({column_name:p})=>`curr."${p}" AS "${p}"`).join(`,
`)},
                    ARRAY[]::text[] AS __changed_columns__
                  FROM curr
                  LEFT JOIN prev ON curr."${s}" = prev."${s}"
                  WHERE prev."${s}" IS NULL
                UNION ALL
                  -- DELETE operations: Include only the primary key
                  SELECT 
                    'DELETE' AS __op__,
                    ${w.map(({column_name:p,data_type:$,udt_name:ee})=>p===s?`prev."${p}" AS "${p}"`:`NULL${$==="USER-DEFINED"?`::${ee}`:""} AS "${p}"`).join(`,
`)},
                      ARRAY[]::text[] AS __changed_columns__
                  FROM prev
                  LEFT JOIN curr ON prev."${s}" = curr."${s}"
                  WHERE curr."${s}" IS NULL
                UNION ALL
                  -- UPDATE operations: Include only changed columns
                  SELECT 
                    'UPDATE' AS __op__,
                    ${w.map(({column_name:p,data_type:$,udt_name:ee})=>p===s?`curr."${p}" AS "${p}"`:`CASE 
                              WHEN curr."${p}" IS DISTINCT FROM prev."${p}" 
                              THEN curr."${p}"
                              ELSE NULL${$==="USER-DEFINED"?`::${ee}`:""}
                              END AS "${p}"`).join(`,
`)},
                      ARRAY(SELECT unnest FROM unnest(ARRAY[${w.filter(({column_name:p})=>p!==s).map(({column_name:p})=>`CASE
                              WHEN curr."${p}" IS DISTINCT FROM prev."${p}" 
                              THEN '${p}' 
                              ELSE NULL 
                              END`).join(", ")}]) WHERE unnest IS NOT NULL) AS __changed_columns__
                  FROM curr
                  INNER JOIN prev ON curr."${s}" = prev."${s}"
                  WHERE NOT (curr IS NOT DISTINCT FROM prev)
                )
              SELECT * FROM data_diff;
            `)}D=await Promise.all(f.map(T=>y.listen(`"table_change__${T.schema_oid}__${T.table_oid}"`,async()=>{B()})))})};await N();let B=se(async()=>{if(d.length===0&&h)return;let y=!1;for(let c=0;c<5;c++)try{await e.transaction(async f=>{await f.exec(`
                INSERT INTO live_query_${u}_state${_} 
                  SELECT * FROM live_query_${u}_view;
              `),h=await f.query(`EXECUTE live_query_${u}_diff${_};`),_=_===1?2:1,await f.exec(`
                TRUNCATE live_query_${u}_state${_};
              `)});break}catch(f){if(f.message===`relation "live_query_${u}_state${_}" does not exist`){y=!0,await N();continue}else throw f}vt(d,[...y?[{__op__:"RESET"}]:[],...h.rows])}),F=y=>{if(S)throw new Error("Live query is no longer active and cannot be subscribed to");d.push(y)},L=async y=>{y?d=d.filter(c=>c!==y):d=[],d.length===0&&!S&&(S=!0,await e.transaction(async c=>{await Promise.all(D.map(f=>f(c))),await c.exec(`
              DROP VIEW IF EXISTS live_query_${u}_view;
              DROP TABLE IF EXISTS live_query_${u}_state1;
              DROP TABLE IF EXISTS live_query_${u}_state2;
              DEALLOCATE live_query_${u}_diff1;
              DEALLOCATE live_query_${u}_diff2;
            `)}))};return l?.aborted?await L():l?.addEventListener("abort",()=>{L()},{once:!0}),await B(),{fields:h.fields.filter(y=>!["__after__","__op__","__changed_columns__"].includes(y.name)),initialChanges:h.rows,subscribe:F,unsubscribe:L,refresh:B}},async incrementalQuery(r,a,s,m){let l;if(typeof r!="string"&&(l=r.signal,a=r.params,s=r.key,m=r.callback,r=r.query),!s)throw new Error("key is required for incremental queries");let d=m?[m]:[],u=new Map,S=new Map,_=[],h=!0,{fields:D,unsubscribe:N,refresh:B}=await i.changes(r,a,s,O=>{for(let f of O){let{__op__:w,__changed_columns__:T,...g}=f;switch(w){case"RESET":u.clear(),S.clear();break;case"INSERT":u.set(g[s],g),S.set(g.__after__,g[s]);break;case"DELETE":{let p=u.get(g[s]);u.delete(g[s]),p.__after__!==null&&S.delete(p.__after__);break}case"UPDATE":{let p={...u.get(g[s])??{}};for(let $ of T)p[$]=g[$],$==="__after__"&&S.set(g.__after__,g[s]);u.set(g[s],p);break}}}let y=[],c=null;for(let f=0;f<u.size;f++){let w=S.get(c),T=u.get(w);if(!T)break;let g={...T};delete g.__after__,y.push(g),c=w}_=y,h||Z(d,{rows:y,fields:D})});h=!1,Z(d,{rows:_,fields:D});let F=O=>{d.push(O)},L=async O=>{O?d=d.filter(y=>y!==O):d=[],d.length===0&&await N()};return l?.aborted?await L():l?.addEventListener("abort",()=>{L()},{once:!0}),{initialResults:{rows:_,fields:D},subscribe:F,unsubscribe:L,refresh:B}}};return{namespaceObj:i}},Nt={name:"Live Queries",setup:It};async function Ee(e,t){return(await e.query(`
      WITH RECURSIVE view_dependencies AS (
        -- Base case: Get the initial view's dependencies
        SELECT DISTINCT
          cl.relname AS dependent_name,
          n.nspname AS schema_name,
          cl.oid AS dependent_oid,
          n.oid AS schema_oid,
          cl.relkind = 'v' AS is_view
        FROM pg_rewrite r
        JOIN pg_depend d ON r.oid = d.objid
        JOIN pg_class cl ON d.refobjid = cl.oid
        JOIN pg_namespace n ON cl.relnamespace = n.oid
        WHERE
          r.ev_class = (
              SELECT oid FROM pg_class WHERE relname = $1 AND relkind = 'v'
          )
          AND d.deptype = 'n'

        UNION ALL

        -- Recursive case: Traverse dependencies for views
        SELECT DISTINCT
          cl.relname AS dependent_name,
          n.nspname AS schema_name,
          cl.oid AS dependent_oid,
          n.oid AS schema_oid,
          cl.relkind = 'v' AS is_view
        FROM view_dependencies vd
        JOIN pg_rewrite r ON vd.dependent_name = (
          SELECT relname FROM pg_class WHERE oid = r.ev_class AND relkind = 'v'
        )
        JOIN pg_depend d ON r.oid = d.objid
        JOIN pg_class cl ON d.refobjid = cl.oid
        JOIN pg_namespace n ON cl.relnamespace = n.oid
        WHERE d.deptype = 'n'
      )
      SELECT DISTINCT
        dependent_name AS table_name,
        schema_name,
        dependent_oid AS table_oid,
        schema_oid
      FROM view_dependencies
      WHERE NOT is_view; -- Exclude intermediate views
    `,[t])).rows.map(i=>({table_name:i.table_name,schema_name:i.schema_name,table_oid:i.table_oid,schema_oid:i.schema_oid}))}async function we(e,t,n){let i=t.filter(r=>!n.has(`${r.schema_oid}_${r.table_oid}`)).map(r=>`
      CREATE OR REPLACE FUNCTION "_notify_${r.schema_oid}_${r.table_oid}"() RETURNS TRIGGER AS $$
      BEGIN
        PERFORM pg_notify('table_change__${r.schema_oid}__${r.table_oid}', '');
        RETURN NULL;
      END;
      $$ LANGUAGE plpgsql;
      CREATE OR REPLACE TRIGGER "_notify_trigger_${r.schema_oid}_${r.table_oid}"
      AFTER INSERT OR UPDATE OR DELETE ON "${r.schema_name}"."${r.table_name}"
      FOR EACH STATEMENT EXECUTE FUNCTION "_notify_${r.schema_oid}_${r.table_oid}"();
      `).join(`
`);i.trim()!==""&&await e.exec(i),t.map(r=>n.add(`${r.schema_oid}_${r.table_oid}`))}var Z=(e,t)=>{for(let n of e)n(t)},vt=(e,t)=>{for(let n of e)n(t)};0&&(module.exports={live});
//# sourceMappingURL=index.cjs.map