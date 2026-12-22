//! 4523 words and what PostgreSQL 17's `english_stem` makes of each, recorded with `ts_lexize`.
//! `word` alone is its own stem, `word:stem` isn't, and `word!` is a stop word. In parts, as
//! one string this long has no proof.

pub const STEMS: [&str; 11] = [
r"
''tis:'tis aabbcc abandoned:abandon abandoning:abandon abbreviated:abbrevi abca abcable:abcabl abcancy:abcanc abcator:abcat abcy:abci ablealiti:ableal
ableed:able ableement ableentli:ableent ables:abl abli aborting:abort about! above! abs:ab absorbed:absorb acceptance:accept acceptor accessed:access
accidental:accident according:accord account accountedable:accounted accountedality:accounted accountedational:accounted accountedized:accounted
accountedousli:accounted accounts:account accumulate:accumul acknowledged:acknowledg acknowledgements:acknowledg acknowledges:acknowledg
acknowledging:acknowledg acknowledgments:acknowledg aclexplode:aclexplod aclitemout acos:aco acquires:acquir acquisition:acquisit actions:action
active:activ actual actually:actual adaiveness:adaiv adaly:adali adaous adaousli:adaous adc adcable:adcabl adcancy:adcanc adcingly:adc additions:addit
additiveability:additiv additiveanci:additiv additiveedly:additive additiveent:additiv additiveies:additivei addressed:address addsalize:addsal
addsator:addsat adequate:adequ adjusts:adjust administration:administr admission:admiss admit adoptsable:adopts adoptsicate:adopts adoptsiciti:adopts
adoptsing:adopts adoptsiviti:adopts adoptsization:adopts adrator:adrat adrency:adrenc adricity:adric adrion advances:advanc advancing:advanc
advertise:advertis advertised:advertis advertising:advertis affect affects:affect after! again! ageator:ageat ageedly:age ageful:age ageiveness:ageiv
agent ages:age agg agginitval:agginitv aggmfinalmodify:aggmfinalmodifi aggminitval:aggminitv aggnumdirectargs:aggnumdirectarg
aggtransspace:aggtransspac aggtranstype:aggtranstyp agreed:agre agreement ahead al alert alertaliti:alert alertative:alert alertbli:alertbl
alertizing:alert alerts:alert algorithm aliased:alias aliasedability:aliased aliasedanci:aliased aliaseded:aliased aliasedible:aliased
aliasedy:aliasedi aligned:align alike:alik alikeative:alik alikeiviti:alik alitiate:aliti alitiful:aliti alitiism:aliti alive:aliv all!
allballs:allbal allocated:alloc allocations:alloc allow allowance:allow allows:allow alongside's:alongsid alongsidealiti:alongsid
alongsideentli:alongsid alongsideicity:alongsid alongsidement:alongsid alongsideness:alongsid alpine:alpin alpneed:alpne alpnement alpnization:alpniz
alpnly:alpn alternate:altern always:alway alwaysational:always alwaysed:always alwaysenci:always alwaysical:always alwaysly:alwaysli alwaysness:always
am! ambiguity:ambigu ambiguous:ambigu amhandler:amhandl amhandler's:amhandl amhandlerenci:amhandler amhandlerer:amhandler amhandlericate:amhandler
amhandlerive:amhandler amopfamily:amopfamili amoplefttype:amoplefttyp amopopr amoppurpose:amoppurpos amoprighttype:amoprighttyp amprocnum amtype:amtyp
anadyr analyse:analys analysealism:analys analysealiti:analys analysebli:analysebl analyseentli:analys analyseized:analys analyseness:analys
analysis:analysi analytics:analyt analyze:analyz analyzed:analyz analyzing:analyz ancestry:ancestri anchors:anchor anchorsency:anchors
anchorsfulli:anchors anchorsizing:anchors and! andes anew angles:angl announce:announc announced:announc announces:announc answerancy:answer
answerational:answer answerbli:answerbl answeribility:answer answeriviti:answer answerogy:answerogi antarctica anthropics:anthrop any! anyarray
anybodyabli:anybody anybodyational:anybody anybodyeedly:anybodye anybodyment:anybody anycompatible:anycompat
anycompatiblemultirange:anycompatiblemultirang anycompatiblerange:anycompatiblerang anyone's:anyon anyoneence:anyon anyoneible:anyon anyoneizer:anyon
anyonement:anyon anyrange:anyrang anything:anyth anyway apacheed:apache apacheentli:apach apacheied:apachei apacheization:apach apostrophe:apostroph
app appear appearsalize:appears appearses:appears appearsizing:appears appended:append appending:append applications:applic apply:appli
applyentli:applyent applyingism:applying applyingizing:applying applyinglessli:applyingless applyingment:applying applyiveness:applyiv
applyogy:applyogi applyousli:applyous approval:approv approximate:approxim approximated:approxim approximately:approxim approximation:approxim
arbiters:arbit arbitrarily:arbitrarili arbitrary:arbitrari arbitrate:arbitr arcanci:arcanc arcent archived:archiv archiver:archiv archives:archiv
archivesed:archives archivesfulli:archives archivesiciti:archives archivess archivess':archivess arcied:arci arcingly:arc arcizer:arciz args:arg
argument arguments:argument argv arithmetic:arithmet arm arms:arm arnoffant:arnoff arnoffedly:arnof arnoffent:arnoff arnoffizer:arnoff
arnoffly:arnoffli arrange:arrang arrive:arriv arriveate:arriv arrived:arriv arriveentli:arriv arriveies:arrivei arriveing:arriv arrively:arriv
arrives:arriv arsenal arsenic asensitive:asensit aside:asid asind asked:ask asking:ask asks:ask asksabli:asksabl askseed:askse asksous
assertions:assert assignalism:assign assignant:assign assignate:assign assigned:assign assignfulness:assign assigns:assign astraable:astraabl
astraalism:astraal astraful:astra astraive:astraiv asuncion asymmetric:asymmetr atanabli:atan atand atanic:atan ataning:atan atanogy:atanogi
atchesant:atches atchesible:atches atchesism:atches atchesized:atches atchess':atchess ation ational's:ation ationalable:ational ationalance:ational
ationalicate:ational ationalism:ation ationalized:ation ative:ativ atlas atomic:atom atomically:atom atomsedly:atoms atomseedly:atomse atomsic:atoms
atomsiciti:atoms atomsogy:atomsogi attach attacks:attack attcollation:attcol attcompression:attcompress attempts:attempt attgenerated:attgener
atthasmissing:atthasmiss attisdropped:attisdrop attname:attnam attribute:attribut atttypidaliti:atttypid atttypidant:atttypid atttypidies:atttypidi
atttypids:atttypid atttypids':atttypid audits:audit authenticated:authent authenticates:authent authoritative:authorit authorization:author
authorize:author automatic:automat available:avail average:averag averaged:averag averages:averag averagesabli:averages averagesanci:averages
averagesative:averages averagesful:averages awaiting:await awaits:await away axes:axe axis:axi ay backed:back backends:backend backendsabli:backends
backendsal:backends backendseed:backendse backendser:backends backendsibility:backends backendsing:backends backpressure:backpressur
backtrace:backtrac backtracking:backtrack backup backups:backup bad balance:balanc banner baseline:baselin batched:batch bc bcat bcd because!
become:becom becomes:becom been! before! behave:behav behind being! below! beneath beside:besid besidesant:besides besidesize:besides
besidesness:besides bias bid binaries:binari binary:binari bindings:bind binds:bind bitand bitcode:bitcod biteedly:bite bitfulli:bit bitlength
bitwise:bitwis bity:biti biws:biw blah blinded:blind blocking:block blocks:block blowfish body:bodi book bookkeeping:bookkeep books:book bool
booleanal:boolean booleananci:boolean booleanent:boolean booleaner:boolean booleans:boolean boolies:booli boolin boolize:booliz boolness:bool
bools':bool bootable:bootabl booting:boot borrowative:borrow borrowful:borrow borrowic:borrow borrowied:borrowi borrowies:borrowi borrowism:borrow
",
r"
both! boundaries:boundari boundary:boundari bounded:bound bounding:bound boundsbli:boundsbl boundsfulli:bounds boundsism boundsizing:boundsiz
boxed:box boxes:box boy's:boy branch branches:branch branching:branch breakers:breaker breaks:break bridge:bridg brings:bring brokenalize:broken
brokenible:broken brokeningly:broken brokenizer:broken brokenlessli:brokenless brown bt btequalimage:btequalimag btrimability:btrimabl
btrimalism:btrimal btrimbli:btrimbl btrimement btvarstrequalimage:btvarstrequalimag bucket bucketanci:bucket bucketedalism:bucketed
bucketedance:bucketed bucketedator:bucketed bucketedence:bucketed bucketedor bucketes:bucket bucketful:bucket bucketive:bucket buckets:bucket
buffered:buffer buffering:buffer builder builders:builder builders's:builder buildersability:builders buildersabli:builders buildersies:buildersi
buildersized:builders buildersizing:builders builtins:builtin bump bumped:bump bumpibility:bumpibl bumpicate:bumpic bundle:bundl bundled:bundl by!
bypass byteaposance:byteapos byteaposative:byteapos byteaposic:byteapos byteaposingly:byteapos byteaposlessli:byteaposless cache:cach cached:cach
caching:cach cafabli:cafabl cafeed:cafe cafent caficiti:cafic caficity:cafic cafized:cafiz cahillies:cahilli cahillogy:cahillog cahillous:cahil
cahillousli:cahil calculation:calcul calculations:calcul callalism:callal callback callbacks:callback calleedly:calle caller callers:caller
callibility:callibl callive:calliv can! cancel canceling:cancel cancellable:cancel cancellations:cancel cancelled:cancel cancels:cancel
candidate:candid canning capability:capabl capable:capabl capacity:capac captured:captur captures:captur cardinality:cardin carlisle:carlisl
carriage:carriag carry:carri carryator:carryat carryible:carryibl carrying:carri cartesianabli:cartesian cartesianalism:cartesian
cartesianency:cartesian cartesians:cartesian cartesians':cartesian cases:case cast casts:cast castsource:castsourc catability:catabl catalism:catal
catalogs:catalog catative:catat catches:catch cated:cate category:categori cause:caus causes:caus cbrtiveness:cbrtive cbrts ceiling:ceil cells:cell
cents:cent century:centuri certainly:certain certificate:certif certificates:certif cfgeedly:cfgeed cfgparser cfgy:cfgi chagos:chago chained:chain
chaining:chain chains:chain challenge:challeng chance:chanc changes:chang channels:channel charged:charg charges:charg charin charout
charoutative:charout charoutingly:charout charoutization:charout charoutized:charout cheaper checkable:checkabl checked:check checker
checkeraliti:checker checkerant:checker checkered:checker checkerical:checker checks:check checksum checksummed:checksum childeedly:childe
childence:childenc childes:child childiviti:childiv childrenality:children childrenancy:children childrenentli:children childreningly:children
childrenlessli:childrenless choices:choic choose:choos choosealize:chooseal chooseentli:chooseent chooseingly:choos chosen cidin cidr circle:circl
circleation:circleat circlebli:circlebl circleenci:circleenc circleingly:circl citextin citextout civil claimed:claim claiming:claim claims:claim
clamped:clamp clamping:clamp classes:class classifier:classifi classoidal:classoid classoidation:classoid classoidedly:classoid classoideed:classoide
classoides:classoid classoidousli:classoid cleartext clientcert clip clmul clocks:clock cloned:clone clonesability:clones clonesable:clones
clonesative:clones clonesible:clones clonesizer:clones clonesment:clones cloning:clone close closed:close closes:close closing:close closure:closur
clr clredly:clred clrsing clrsly:clrsli clustering:cluster cminanci:cminanc cminative:cminat cminizer:cminiz cminogy:cminogi cminousness:cminous
coarse:coars codebase:codebas codesancy:codes codeseed:codese codeses:codes codesible:codes codesize:codes codesized:codes codex coerce:coerc
coerced:coerc coerces:coerc coercingabli:coercing coercingance:coercing coercingement:coercing coercingence:coercing coercingible:coercing
coercingic:coercing coincide:coincid col collapsed:collaps collation:collat collationedly:collat collationiciti:collation collationicity:collation
collationization:collation collationor collcollate:collcol collctypeation:collctyp collctypeement:collctyp collctypeiciti:collctyp
collctypeogy:collctypeogi collctypey collect collected:collect collencoding:collencod collicurules:collicurul colliding:collid collname:collnam
collprovider:collprovid combination:combin combine:combin combinedate:combined combinedative:combined combinedfulli:combined combines:combin command
commands:command commandsful:commands commandsic:commands commandsive:commands commandsousness:commands commandss commentality:comment
commentible:comment commenticity:comment commentogi comments:comment committing:commit commun commune communicates:communic communication:communic
communing:commune communingly:commune communism community:communiti communive:communiv communization:communiz communy:communi commutative:commut
commutator:commut commute:commut commuted:commut compaction:compact companion comparable:compar compare:compar compareable:compar comparealize:compar
compareency:compar comparison comparisons:comparison compatibility:compat compensate:compens compensation:compens competed:compet competing:compet
compile:compil compiled:compil compiler:compil complete:complet completed:complet completes:complet completion:complet components:compon
composite:composit compositeability:composit compositealize:composit compositeent:composit compositeible:composit compositeizer:composit
compositeogy:compositeogi composites:composit compress compresses:compress compression:compress compute:comput computed:comput concatenates:concaten
concatenation:concaten concatenations:concaten concrete:concret concurrency:concurr cond condeferrable:condeferr condeferred:condef conds:cond
confdeltype:confdeltyp confidently:confid configurable:configur configuration:configur configurations:configur configured:configur confined:confin
confirmed:confirm confirmedancy:confirmed confirmedant:confirmed confirmedate:confirmed confirmededly:confirmed confirmedousli:confirmed
conflated:conflat conflict conflictement:conflict conflicter:conflict conflictied:conflicti conflictingly:conflict conflictize:conflict
conflicts:conflict conflictsfulness:conflicts conflictsingly:conflicts conflictsiviti:conflicts conforencoding:conforencod confrelid conindid
conjunctative:conjunct conjunctency:conjunct conjunctization:conjunct conjunctor conkey connameent:connam connameibility:connam connameive:connam
connameization:connam connamey connection:connect conninfoal:conninfo conninfoaliti:conninfo conninfoational:conninfo conninfoer:conninfo
conninfoness:conninfo conninfos':conninfo conowner:conown conparentid consecutive:consecut consequence:consequ consequences:consequ
conservative:conserv conservatively:conserv consistent:consist consists:consist const constraints:constraint constructing:construct
construction:construct consulted:consult consume:consum consumer:consum consumeralism:consumer consumerency:consumer consumerent:consumer
",
r"
consumerful:consum consumerogy:consumerogi consumes:consum consuming:consum contained:contain container:contain containment:contain contention:content
contents:content context contexts:context contiguous:contigu continuation:continu continues:continu continuously:continu control controlled:control
controls:control contype:contyp convenience:conveni convention:convent converge:converg conversions:convers converting:convert converts:convert
convertsational:converts convertseedly:convertse convertsiviti:converts convertsment:converts coordinates:coordin copies:copi corrected:correct
correcting:correct corrections:correct correlated:correl correlation:correl corresponding:correspond corrupt corruption:corrupt cos cosd cosh cosmos
counted:count coupled:coupl coupling:coupl coverageanci:coverag coverageative:coverag coverageenci:coverag coverageicity:coverag covering:cover cr
crasheseedly:crashese crashesement:crashes crashesicate:crashes crashesicity:crashes create:creat createalism:createal createes:create
createogy:createogi createor createrole:createrol creates:creat cried:cri cries:cri criterion critical:critic crosses:cross crypt crypto
cryptographic:cryptograph ct ctoration:ctorat ctorful:ctor ctoricity:ctoric ctoried:ctori ctorive:ctoriv curated:curat curly:cur
currentlyality:currently currentlyational:currently currentlyiciti:currently currentlyingly:current cursors:cursor curves:curv customized:custom
damaged:damag dangling:dangl dat databases:databas datacl datagrams:datagram datatypes:datatyp datatypesation:datatypes datatypesicate:datatypes
datatypesies:datatypesi datatypesousli:datatypes datatypesy:datatypesi daterange:daterang dates:date daticurules:daticurul datid
datistemplate:datistempl datlocaleability:datlocal datlocaleation:datlocal datlocalement:datlocal datlocaleousli:datlocal datlocprovider:datlocprovid
dattablespace:dattablespac davis:davi days:day dbidalism:dbidal dbidance:dbidanc dbidenci:dbidenc dbidic dbnameation:dbnameat dbnameational:dbnameat
dbnameing:dbname dbnameli:dbname dbnameous dc ddl deadline:deadlin deadlocks:deadlock dealloc dearmor debug december:decemb decided:decid
decisions:decis declarations:declar declare:declar declared:declar declares:declar declassify:declassifi decline:declin decode:decod decoded:decod
decoder:decod decoding:decod decrease:decreas dedicated:dedic deep deeply:deepli defaclaclalism:defaclacl defaclaclative:defaclacl
defaclacles:defaclacl defaclaclful:defaclacl defaclaclization:defaclacl defaclnamespace:defaclnamespac defaclobjtype:defaclobjtyp defaclrole:defaclrol
defaultibility:default defaultingly:default defaultly:default defaultment:default defaults:default deferrable:deferr deferred:defer defers:defer
defined:defin definer:defin defines:defin deforming:deform defs:def deletes:delet deliberate:deliber deliver:deliv delivered:deliv delivering:deliv
delivers:deliv demo denialsancy:denials denialsate:denials denialser:denials denialsible:denials denialsicate:denials denotes:denot denoting:denot
dense:dens denselyalism:densely denselyed:dens denselyible:densely denselyic:densely denselyous:densely deparsing:depars dependencies:depend
dependents:depend depending:depend depends:depend depper deps:dep deptype:deptyp der dereferenced:dereferenc derive:deriv derives:deriv
derivesator:derives derivesbli:derivesbl deriveser:derives derivesizer:derives descendants:descend descending:descend describe:describ
describes:describ describing:describ description:descript descriptions:descript desired:desir destination:destin details:detail detected:detect
determine:determin determined:determin deterministic:determinist detoasted:detoast developer:develop deviation:deviat device:devic dexp
diagnostic:diagnost diagonal:diagon dictionaries:dictionari dictionary:dictionari dictnamespace:dictnamespac dictowner:dictown dictownerancy:dictowner
dictownerate:dictowner dictowneredly:dictown dictownereedly:dictownere dictownerer:dictowner dictownerizer:dictowner did! dies:die diff
differences:differ different:differ differentiator:differenti differentiators:differenti digit digital:digit digits:digit dimension:dimens
dimensions:dimens dims:dim directed:direct directly:direct directlyality:directly directlyed:direct directlyent:directly directlyization:directly
directlyize:directly directories:directori dirtied:dirti dirties:dirti dirty:dirti disable:disabl disabled:disabl disables:disabl disagree:disagre
disagrees:disagre disallowbli:disallowbl disallowed:disallow disallowies:disallowi disallowization:disallow disappear disappears:disappear
disaster:disast discarded:discard discarding:discard discipline:disciplin disconnection:disconnect disconnects:disconnect discovered:discov
discovery:discoveri discoveryful:discovery discoveryiciti:discovery discoveryied:discoveryi discoveryized:discovery discriminants:discrimin
disjunction:disjunct dispersion:dispers displacement:displac displayedible:displayed displayedies:displayedi displayediviti:displayed
displayedize:displayed displaying:display displays:display distances:distanc distinctability:distinct distinctality:distinct distinctalize:distinct
distinctbli:distinctbl distinctli:distinct distinguish distinguishable:distinguish div diverged:diverg divides:divid divisor dm dockerfile:dockerfil
docs:doc docsenci:docsenc docsive:docsiv document does! doing! domain domains:domain don! dooms:doom dotation:dotat dotence:dotenc dotent
dotfulness:dot doticate:dotic dotousness:dotous dotted:dot double:doubl downward drained:drain draw draws:draw drive driven driveraliti:driver
driverality:driver driverative:driver driveringly:driver driverly:driver driverousli:driver drivers:driver drives:drive dropdb dropped:drop
droppingable:dropping droppingational:dropping droppingeedly:droppinge droppingli:dropping drops:drop dround dst dstancy:dstanci dstizing:dstize due
dumpance:dumpanc dumpeed:dumpe dumpiviti:dumpiv dumpogi duplicates:duplic dups:dup durability:durabl durable:durabl durably:durabl durations:durat
during! dx dying:die dyingedly:dying dyingentli:dyingent dyingfulness:dying dyingible:dyingibl dyingizer:dyingiz dyingousness:dyingous
dynamically:dynam each! earlialism:earlial earlied:ear earliic earliied:earlii early:earli earring east ecdh ecdhement ecdhment ecdsa edit editor
edits:edit edly:ed edwards:edward edwardsant:edwards edwardsiviti:edwards edwardsization:edwards edwardsogi eedlyeed:eedlye eedlying:eed
eedlyize:eedlyiz effective:effect efficient:effici efficiently:effici elects:elect element elides:elid else:els elseif embedded:embed emitted:emit
emptyator:emptyat emptyed:empti emptyedly:empti emptyer emptyiveness:emptyiv enabled:enabl enables:enabl enclose:enclos encloseative:enclos
encloseicity:enclos encloseizer:enclos encloseness:enclos encoded:encod encoder:encod encodes:encod encoding:encod encodings:encod encrypt
encrypted:encrypt encryption:encrypt end endable:endabl endence:endenc endentli:endent endical:endic ending:end endingly:end enforce:enforc
enforcealiti:enforc enforceanci:enforc enforceentli:enforc enforceiveness:enforc enforceogy:enforceogi engine:engin engines:engin english
",
r"
enjoyed:enjoy enough ensure:ensur ensures:ensur ensuring:ensur enter entered:enter enters:enter entire:entir entirely:entir entity:entiti
entriesate:entries entriesentli:entries entrieses:entries entriesicate:entries entriesize:entries entriesness:entries enumtypid env envelope:envelop
environment:environ envoyedly:envoy envoyent:envoy envoyibility:envoy envoyment:envoy envoys':envoy eof ephemeral:ephemer equality:equal equals:equal
equateses:equates equatesical:equates equatesive:equates equatesizer:equates equatesness:equates equation:equat equence:equenc erase:eras
erasure:erasur erfcational:erfcat erfciciti:erfcic erfcive:erfciv errcode:errcod error errors:error errs:err escaped:escap escapes:escap
escapesative:escapes escapeseed:escapese escapesousli:escapes escaping:escap escapingation:escaping escapingator:escaping escapingence:escaping
escapingic:escaping escapingingly:escaping especially:especi establish established:establish estimate:estim estimates:estim european evaluated:evalu
evaluates:evalu evaluatesement:evaluates evaluatesizing:evaluates evaluatesous:evaluates evaluating:evalu evaluation:evalu everyone:everyon
everything:everyth everywhere:everywher evicted:evict eviction:evict evidence:evid evtenabled:evten evtevent:evtev evtowner:evtown evttags:evttag
exactly:exact examine:examin examples:exampl exceed except exceptions:except exchange:exchang exchanges:exchang exclality:exclal exclamation:exclam
excler excliveness:excliv exclude:exclud excluded:exclud exec execute:execut executed:execut executes:execut executing:execut exempts:exempt
existed:exist existing:exist exists:exist exit expanded:expand expanding:expand expansions:expans expected:expect expects:expect
experimental:experiment expiryed:expiri expiryent:expiry expiryible:expiry expiryization:expiry expiryizer:expiry explodeable:explod
explodeator:explod explodefulness:explod explodement:explod explodeogy:explodeogi exponents:expon export export's:export exportant:export
exporticity:export exportied:exporti exportingly:export exportli:export expose:expos exposed:expos exposedant:exposed exposedative:exposed
exposeded:exposed exposedeed:exposede exposediviti:exposed exposing:expos exposure:exposur exprate:exprat exprent expression:express
expressions:express expricity:expric exprion exprism exprs:expr extended:extend extension:extens extensions:extens extensive:extens extents:extent
exterior extname:extnam extnamespace:extnamespac extowner:extown extra extracts:extract extras:extra extrelocatable:extrelocat extrema
extversion:extvers facilitate:facilit factorial:factori fails:fail fair fallable:fallabl fallback's:fallback fallbacked:fallback
fallbackeedly:fallbacke fallbacker:fallback falles:fall fallfulli:fall fallible:fallibl falling:fall fallingal:falling fallingate:falling
fallingic:falling fallingism:falling falliveness:falliv fallment fallousness:fallous falls:fall fals:fal families:famili far's:far farance:faranc
farative:farat fast fastest fd fdatasyncalize:fdatasync fdatasyncancy:fdatasync fdatasyncfulness:fdatasync fdatasyncous:fdatasync fdff's:fdff
fdffible:fdffibl fdffies:fdffi fdwhandler feature:featur features:featur feed feffies:feffi feffized:feffiz feffousli:feffous feffs:feff fekete:feket
fenced:fenc fencing:fenc fetch fetched:fetch fetchedable:fetched fetchedalism:fetched fetchedeedly:fetchede fetchediveness:fetched fetchedizer:fetched
fetchedizing:fetched fewest ff fffdacbb ffff fi figuresant:figures figuresenci:figures figuresentli:figures figuresism:figures figuresy:figuresi file
filename:filenam filenames:filenam filing:file fillerence:filler fillericiti:filler fillerization:filler fillingative:filling fillingize:filling
fillingized:filling fillingizer:filling fillingly:fill fills:fill filters:filter finished:finish finite:finit firesical:fires firesive:fires
firesly:firesli firesousli:fires fixing:fix fixture:fixtur fixtureable:fixtur fixtureent:fixtur fizzed:fizz flag flagged:flag flags:flag flatten
flattenedalize:flattened flattenedance:flattened flattenedational:flattened flattenedentli:flattened flattenedful:flattened flattenedor
flattening:flatten floating:float floats:float flooring:floor flow flushed:flush flushentli:flushent flushies:flushi flushing:flush flushy:flushi fo
folders:folder follow followability:follow followbli:followbl followlessli:followless followly:followli follows':follow followsalism:follows
followsalize:follows followsentli:follows followsicate:follows followsly:followsli followss':followss for! forbids:forbid forcedant:forced
forcedative:forced forcedicate:forced forcedied:forcedi forceds':forc forces:forc forgets:forget forked:fork forks:fork formalabli:formal
formaler:formal formalize:formal formalli:formal formalousness:formal formals':formal formatted:format formatter:formatt formatteralize:formatter
formatterative:formatt formatteribility:formatter formatterization:formatter formed:form forms:form formulas:formula forwarded:forward
forwarding:forward foxal foxance:foxanc foxingly:fox foxize:foxiz foxizer:foxiz fractions:fraction frame framing:frame freedom freezeanci:freezeanc
freezeful:freez freezeical:freezeic freezeies:freezei freezeogy:freezeogi freezes:freez freqs:freq freqsalism:freqsal freqsfulli:freqs
freqsicity:freqsic freqsogy:freqsogi freqsousness:freqsous freshly:fresh from! frontal frontanci:frontanc fronticate:frontic frontiveness:frontiv
frontli:front ft ftoptionsancy:ftoptions ftoptionsative:ftoptions ftoptionsibility:ftoptions ftoptionsic:ftoptions funcs:func functionability:function
functionally:function functionent:function functionentli:function functionibility:function functions:function fuzzy:fuzzi fzero gained:gain
gainsalism:gainsal gainsency:gainsenc gaps:gap garbage:garbag gate gathersement:gathers gathersent:gathers gathersicity:gathers gathersogy:gathersogi
gathersous:gathers gcd general generate:generat generating:generat generation:generat generic gentlality:gentlal gentliciti:gentlic gentliviti:gentliv
gently:gentl geomean geometric:geometr geometric's:geometr geometricate:geometr geometriciveness:geometric geometriclessli:geometricless
geometricousness:geometric getting:get ginarrayconsistent:ginarrayconsist ginarraytriconsistent:ginarraytriconsist ginhandler:ginhandl github
gives:give giving:give global gmt goal goals:goal goods:good grade granted:grant grantee:grante grantors:grantor grantorsalize:grantors
grantorsence:grantors grantorsfulli:grantors grantorsiviti:grantors grants:grant greatest greedy:greedi greenwich greeting:greet gregorian
gridability:gridabl gridalize:gridal gridism gridive:gridiv gridiveness:gridiv gridness:grid group grows:grow gtsvectorbli:gtsvectorbl
gtsvectorement:gtsvector gtsvectorfulness:gtsvector gtsvectoricate:gtsvector gtsvectorized:gtsvector guarantee:guarante guaranteed:guarante
guards:guard guidance:guidanc guide:guid gular gumentbli:gumentbl gumenteedly:gumente gumentence:gument gumentogy:gumentogi gy ha had! halving:halv
handleate:handleat handled:handl handleiciti:handleic handleingly:handl handleizer:handleiz handoffality:handoff handoffance:handoff
",
r"
handoffent:handoff handoffing:handof handoffizer:handoff happensent:happens happenses:happens happensic:happens happensingly:happens hard harness:har
harnesses:har has! hashbpchar hashcharextended:hashcharextend hashed:hash hashenumextended:hashenumextend hashhandler:hashhandl hashinet hashing:hash
hashmacaddrextended:hashmacaddrextend hashtextextended:hashtextextend hashvarlenaextended:hashvarlenaextend hasindexes:hasindex hastriggers:hastrigg
having! hdral hdrate hdrency:hdrenci hdrfulli hdrli he! headers:header headlineability:headlin headlineal:headlin headlineate:headlin
headlineedly:headline headlineize:headlin heap hemispheres:hemispher herring herselfalize:herself herselfancy:herself herselfative:herself
herselfence:herself hh hhh hide higheres:higher higherfulness:higher higherly:higher higherous:higher highers':higher highest highical:highic
highicity:highic highlightall:highlightal highment highousli:highous himself! hints:hint hissing:hiss histograms:histogram historical:histor
history's:histori historyed:histori historyible:history historyic:history historyiviti:history hitalism:hital hitalize:hital hitance:hitanc
hiticity:hitic hitingly:hite hitsable:hitsabl hitsance:hitsanc hitsousness:hitsous hitss':hitss hms holdable:holdabl holding:hold honour hoped:hope
hoping:hope hopped:hop hostname:hostnam hostsslable:hostsslabl hostssled:hostssl hostsslency:hostsslenc hour howe howeance:howeanc howeation:howeat
howeence:howeenc howeing:how however:howev hv hyphenated:hyphen hyphens:hyphen hypothetical:hypothet hz icate:icat idempotent:idempot
identically:ident identifiers:identifi identify:identifi identities:ident idl idly:idl idx ie if! iff ignore:ignor image:imag immediate:immedi
immediately:immedi impl implementation:implement implementations:implement implemented:implement implementing:implement implicitly:implicit
imply:impli inc incarnation:incarn included:includ inclusion:inclus inclusionalize:inclusion inclusionence:inclusion inclusionibility:inclusion
inclusionment:inclusion inclusionousli:inclusion incoming:incom incomingal:incoming incomingator:incoming incomingingly:incoming increaseeed:increasee
increaseies:increasei increaseiviti:increas increment increments:increment indcollation:indcol indefinite:indefinit indents:indent
independently:independ indexes:index indexname:indexnam indexnameate:indexnam indexnameous:indexnam indexnameousli:indexnam indexprs:indexpr
indicates:indic indication:indic indicative:indic indices:indic indicesal:indices indicesied:indicesi indicesingly:indices indicesousli:indices
indisexclusion:indisexclus indislive:indisl indisready:indisreadi indisreplident:indisreplid individuals:individu indnkeyatts:indnkeyatt
indoptionaliti:indopt indoptionement:indoption indoptionibility:indoption indoptioniviti:indoption indoptionment:indoption indpred:indpr indrelid
infer inference:infer infrastructure:infrastructur inhdetachpending:inhdetachpend inheritance:inherit inherits:inherit inhparent:inhpar
initialize:initi initially:initi initprivsability:initprivs initprivsabli:initprivs initprivsive:initprivs initprivsiviti:initprivs
initprivsousness:initprivs injection:inject inning inputs:input insensitive:insensit insensitively:insensit insert inserter:insert insertion:insert
inserttrue:inserttru inside:insid installation:instal installs:instal instance:instanc instants:instant instruction:instruct integrate:integr
integrated:integr intenteed:intente intentfulness:intent intenticate:intent intentive:intent intentization:intent intentousness:intent inter
interfaces:interfac internal:intern internally:intern internet interoperability:interoper interpolated:interpol interpretation:interpret
interpreter:interpret interpreting:interpret intersect intersection:intersect interval:interv intricate:intric intype:intyp inv invalidated:invalid
invariants:invari inverses:invers investigate:investig invisible's:invis invisibleate:invisibl invisibleation:invisibl invisibleibility:invisibl
invisibleicity:invisibl invocation:invoc invoice:invoic invoked:invok invoked's:invok invokedative:invoked invokeded:invoked invokedes:invoked
invoker:invok invokeranci:invoker invokerate:invoker invokerenci:invoker invokerible:invoker invokerization:invoker invokeror invokes:invok
invoking:invok io irrelevant:irrelev isempty:isempti isnull:isnul isolation:isol isstdalize:isstdal isstdbli:isstdbl isstdence:isstdenc
isstdied:isstdi isstdization:isstdiz issue:issu issuing:issu isut items:item iter iterate:iter iterative:iter iterator:iter ix ization:izat jacobian
jdbc jefe jn joinable:joinabl joiners:joiner joining:join joint jsonbality:jsonbal jsonbenci:jsonbenc jsonbiciti:jsonbic jsonbingly:jsonb jsonbion
judge:judg judgedalize:judged judgedative:judged judgedbli:judgedbl judgedicity:judged judgedied:judgedi judgement julian julyability:julyabl
julyable:julyabl julyicity:julyic julyive:julyiv junable:junabl junalism:junal junality:junal junanci:junanc junfulness:jun junousli:junous
justify:justifi karatsuba keeping:keep keeps:keep kept kernels:kernel keyed:key keys:key keytypebli:keytypebl keytypeed:keytype keytypefulness:keytyp
keytypeogy:keytypeogi keytypeousli:keytyp keyword keywords:keyword killalism:killal killed:kill killiciti:killic killicity:killic killization:killiz
killy:killi kilobyte:kilobyt kilobytes:kilobyt kilobytes's:kilobyt kilobytesedly:kilobytes kilobytesible:kilobytes kilobytesment:kilobytes km kraitd
kraitdable:kraitdabl kraitdabli:kraitdabl kraitdbational:kraitdbat kraitdbbli:kraitdbbl kraitdbing:kraitdb kraitdbingly:kraitdb kraitdbness:kraitdb
kraitdied:kraitdi kraitdiveness:kraitdiv kraitdor labelledabli:labelled labelledentli:labelled labelledism:labelled labelledize:labelled
labelledizing:labelled labels:label lack lackedability:lacked lackedibility:lacked lackeding:lacked lacks:lack ladies:ladi lanacl land lands:land
lanes:lane language:languag languagesancy:languages languagesation:languages languagesiviti:languages languagesization:languages languagess
laninline:laninlin lanowner:lanown lanpltrusted:lanpltrust lanvalidator:lanvalid large:larg larger largeralize:larger largericiti:larger
largerize:larger largerness:larger largerogi last lastfulness:last lastive:lastiv lastly:last lastness:last lastousness:lastous lasts:last
latches:latch latest launched:launch lawrence:lawrenc lax lay layer layers:layer layouts:layout leading:lead leak leaked:leak leap leaping:leap
leapiveness:leapiv lease:leas leave:leav leavingalism:leaving leavingational:leaving leavingbli:leavingbl leavingic:leaving leavingies:leavingi
leavingor ledger legacy:legaci lends:lend length lengths:length leveled:level levelededly:leveled leveledent:leveled leveledies:leveledi
leveledizing:leveled leveledousness:leveled lex lexed:lex lexeme:lexem lexeranci:lexer lexerate:lexer lexerive:lexer lexerizing:lexer libabli:libabl
libc libeed:libe libent libpqative:libpqat libpqes:libpq libpqiciti:libpqic library:librari license:licens lies:lie lifetime:lifetim
lifetimes's:lifetim lifetimesance:lifetimes lifetimesate:lifetimes lifetimesism:lifetimes lifetimesizing:lifetimes likely:like limb limbs:limb
",
r"
limitations:limit limits:limit line lines:line link linkability:linkabl linkation:linkat linkizing:linkiz linkousness:linkous links':link listed:list
listened:listen listeners:listen listening:listen listens:listen listens's:listen listensaliti:listens listensalize:listens listensedly:listens
listensizing:listens lists:list literally:liter literals:liter little:littl lives:live lj loadable:loadabl loadableeedly:loadablee
loadableiciti:loadabl loadableing:loadabl loadableizing:loadabl loaded:load locale:local locales:local locally:local locals:local localsancy:locals
localseedly:localse localsent:locals localsicate:locals localsism:locals localsiviti:locals locator:locat locators:locat locktype:locktyp log
logability:logabl logarithmic:logarithm logency:logenc logged:log logging:log logical:logic logicalency:logical logicalful:logic logicalizing:logic
logicalous:logical logins:login logiveness:logiv logs:log logsic logsiciti:logsic logsies:logsi lomacl lomaclabli:lomacl lomaclic:lomacl
lomaclism:lomacl lomacls:lomacl longer lookahead looks:look lookups:lookup loop loopback looped:loop loops:loop loose:loos loserency:loser
losering:loser loserlessli:loserless loss losseseed:lossese lossesing:losses losseslessli:lossesless lossy:lossi lowabli:lowabl lowancy:lowanc
lowedly:low lower lowercased:lowercas lowering:lower lowersation:lowers lowerseedly:lowerse lowerses:lowers lowersism:lowers lowersment:lowers lowest
lowicate:lowic lows:low luxuriated:luxuri lying:lie lyingency:lyingenc lyingiciti:lyingic lyingized:lyingiz lyingly:ly machin machine:machin
machinery:machineri machines:machin magic magnitudes:magnitud mailboxes:mailbox main maintained:maintain maintenance:mainten majority:major make
makes:make making:make malformed:malform managed:manag mandatory:mandatori mandatoryality:mandatory mandatoryation:mandatory mandatoryative:mandatory
mandatoryical:mandatory many:mani markers:marker markersality:markers markersenci:markers markersing:markers markersize:markers markersor masked:mask
masking's:mask maskingancy:masking maskinges:masking maskingli:masking masks:mask masterable:master masteration:master masteric:master
masterous:master matched:match matches:match materializes:materi matview matviews:matview maximal:maxim maxwords:maxword maybe:mayb mcrpible:mcrpibl
mcrpive mcrply:mcrpli mdy:mdi meaningful:meaning meaningless measurable:measur measure:measur measuresency:measures measuresfulli:measures
measuresied:measuresi measuresogi measuresous:measures meetant meetes:meet meetfulli:meet meetiviti:meetiv meetly:meet members:member membership
memberships:membership memoization:memoiz ment merge:merg merged:merg merges:merg mergesal:merges mergesancy:merges mergeseed:mergese
mergesicity:merges mergesizer:merges mergeslessli:mergesless merging:merg messages:messag metapages:metapag metaphone:metaphon methods:method
metrics:metric mg microarchitectures:microarchitectur micros:micro midnight midpoint migration:migrat mil milestone:mileston milestones:mileston
mils:mil minfreq minimal:minim minutesation:minutes minutesbli:minutesbl minuteseed:minutese minuteslessli:minutesless minutesousness:minutes
minvalue:minvalu minvalueable:minvalu minvalueabli:minvalu minvalueative:minvalu minvaluees:minvalue minvaluefulness:minvalu minvalueness:minvalu
minwords:minword minwordsaliti:minwords minwordsfulness:minwords minwordsibility:minwords minwordsic:minwords minwordsied:minwordsi
minwordsingly:minwords mismatched:mismatch mismatches:mismatch misread misses:miss mississippi mistakes:mistak mixanci:mixanc mixency:mixenc
mixingly:mix mixion mnr mnrative:mnrativ mnribility:mnribil mnrible:mnribl mnricate:mnricat mnried:mnri mnry:mnri mod modification:modif
modifier:modifi modify:modifi modules:modul mol moments:moment mon mondayalism:monday mondayance:monday mondayative:monday mondayibility:monday
mondayness:monday money monitoring:monitor monotonicable:monotonic monotonical:monoton monotonicedly:monoton monotonicli:monoton
monotonicment:monotonic moonency:moonenc moones:moon mooniviti:mooniv moscow motivated:motiv mounted:mount movesabli:moves movesaliti:moves
movesate:moves movesement:moves movesize:moves moving:move mr ms msecs:msec msgable:msgabl msgize multidimensional:multidimension multipleable:multipl
multipleant:multipl multipleies:multiplei multiples:multipl multiplication:multipl multiplier:multipli multiplying:multipli multiranges:multirang
mutable:mutabl mutation:mutat mutations:mutat my! nagle:nagl named:name namein namely:name nameout namespace:namespac naming:name
nanoseconds:nanosecond napping:nap narrow narrowing:narrow ndigits:ndigit nearly:near needs:need negate:negat negated:negat negation:negat
negationational:negation negationence:negation negationentli:negation negationes:negation negationousness:negation negations:negat negatives:negat
neither networks:network newerancy:newer newerement:newer neweres:newer newerism:newer newers':newer newline:newlin newly:newli news
nextvaleed:nextvale nextvaling:nextval nextvalization:nextval nextvalized:nextval nextvaly:nextvali nhost nibble:nibbl nj nk nlike nmat
nmultiple:nmultipl nn no! nobody:nobodi node nodes:node nodotalism:nodot nodotational:nodot nodotedly:nodot nodotfulness:nodot nodotive:nodot
nodotization:nodot noise:nois nonadjacent:nonadjac nonblocking:nonblock nonce:nonc nonces:nonc noncomment:noncom nondefault nonempty:nonempti
noneuroency:noneuro noneurofulli:noneuro noneuroies:noneuroi noneuroogy:noneuroogi nonintegral:nonintegr nonnull:nonnul nonparticipating:nonparticip
nonsequentially:nonsequenti normalizes:normal not! notation:notat noted:note notes:note nothing:noth notice:notic notifications:notif noting:note
novosibirsk nowhere:nowher nsi nsim nspaclative:nspaclat nspacleed:nspacle nspaclogy:nspaclog nspli nsplitational:nsplitat nsplitiviti:nsplitiv
nsplitized:nsplitiz nsplitlessli:nsplitless nsplity:nspliti nul null numberedant:numbered numberedied:numberedi numberedies:numberedi
numberedli:numbered numerator:numer numeric:numer nummultirange:nummultirang numrange:numrang numsable:numsabl numsaliti:numsal numscans:numscan
numsicity:numsic numslessli:numsless objnamespace:objnamespac objsubid observability:observ observable:observ observation:observ observations:observ
observed:observ observing:observ obtain obtainalize:obtain obtainative:obtain obtainbli:obtainbl obtainenci:obtain obtainousli:obtain
occurrence:occurr occurrences:occurr occurs:occur octets:octet october:octob offending:offend offer offering:offer often oidin oids:oid oidvector ok
okm oldest omits:omit omskable:omskabl omskion omskization:omskiz omskousli:omskous omsks':omsk on! once! one ones:one only! opaque:opaqu opc
opcdefault opcmethod opcnamespace:opcnamespac open opened:open opening:open opens:open operand operates:oper operatesate:operates operatesic:operates
operatesingly:operates operateslessli:operatesless operatesogi operation:oper operationabli:operation operationality:oper operationbli:operationbl
operationical:operation operations:oper operator:oper operators:oper opfname:opfnam opfowner:opfown opr oprcanmerge:oprcanmerg oprcode:oprcod oprcom
",
r"
oprentli:oprent oprful:opr oprjoinal:oprjoin oprjoinant:oprjoin oprjoinied:oprjoini oprjoinism:oprjoin oprname:oprnam oprnamespace:oprnamespac
oprnegate:oprneg oprowner's:oprown oprownerabli:oprowner oprownerentli:oprowner oprownerible:oprowner oprowneriveness:oprowner oprowneriviti:oprowner
optimistic:optimist optimize:optim optimizerence:optimizer optimizerize:optimizer optional:option or! ordered:order orders:order ordinality:ordin
ordinary:ordinari org orphanate:orphan orphanator:orphan orphanenci:orphan orphanible:orphan orphanical:orphan others:other ousness:ous out!
outage:outag outcomes:outcom outgoing:outgo outing outline:outlin outlive:outliv outlivesation:outlives outliveser:outlives outlivesization:outlives
outliveslessli:outlivesless outputs:output outside:outsid outstanding:outstand overflowed:overflow overflowing:overflow overflows:overflow
overloads:overload override:overrid overrides:overrid oversize:overs overview overwrite:overwrit owned:own owneral:owner ownereedly:ownere
ownerentli:owner owneringly:owner owners:owner ownership ownershipability:ownership ownershipized:ownership owning:own owns:own pacificenci:pacific
pacificiviti:pacific pacificized:pacific packingator:packing packingeedly:packinge packinging:packing packingingly:packing packingiviti:packing
pads:pad pagination:pagin pairing:pair pairs:pair pairwise:pairwis panics:panic parallelized:parallel paramabli:param paramance:param paramanci:param
paramed:param parameed:parame parameterentli:parameter parameteried:parameteri parameteringly:paramet parameteriviti:parameter parameters:paramet
parentence:parent parentfulli:parent parenthesized:parenthes parents:parent parents':parent parname:parnam parse:pars parsing:pars partative:partat
partattrs:partattr partentli:partent partexprs:partexpr partial partic partition:partit partitioned:partit partitionwise:partitionwis parts:part
partstrat passed:pass passing:pass passwdant passwdation:passwdat passwdator:passwdat passwdency:passwdenc passwdfulness:passwd passwdicate:passwdic
patch pathological:patholog patience:patienc pattern patterns:pattern patternsancy:patterns patternsement:patterns patternsies:patternsi
patternslessli:patternsless patternsness:patterns pause:paus pauses:paus pend pending:pend peralta perfectly:perfect period periodically:period
permanent:perman permission:permiss permitative:permit permiter:permit permitizer:permit permitli:permit perms:perm permutations:permut
permuteation:permut permuteator:permut permuteical:permut permutely:permut permutey persisted:persist persistence:persist persisting:persist
persists:persist pgcrypto pgdump phases:phase phasesator:phases phaseser:phases phasesiviti:phases phasesizing:phases phasesousness:phases
philips:philip phraseancy:phraseanc phraseedly:phrase phraseical:phraseic phraseiveness:phraseiv phraseousli:phraseous phrases:phrase phys
physical:physic physically:physic physiological:physiolog picked:pick picks:pick picture:pictur pictures:pictur pid pin pinned:pin pinning:pin
pins:pin pinseedly:pinse pinsency:pinsenc pinsibility:pinsibl pipeline:pipelin pivots:pivot pk placeholder:placehold placeholders:placehold
places:place planes:plane planned:plan planning:plan plans:plan platforms:platform plausible:plausibl plpgsql pointers:pointer poisoned:poison pol
policies:polici policy:polici policyname:policynam polpermissive:polpermiss poly:poli polymorphic:polymorph poolers:pooler pooling:pool populate:popul
populated:popul populateded:populated populatedency:populated populatedical:populated populatedment:populated population:popul portable:portabl
portator:portat ports:port position's:posit positionancy:position positioning:posit positions:posit positive:posit posix possible:possibl
postgres:postgr posting:post postmaster:postmast powers:power powfentli:powfent powfiveness:powfiv ppi pre precedence:preced preceding:preced
precise:precis precision:precis predates:predat predicate:predic predicates:predic pref preference:prefer preferring:prefer prefers:prefer prefs:pref
preload preloaded:preload preloading:preload premature:prematur prepare:prepar prepared:prepar prepares:prepar presence:presenc preserve:preserv
preserved:preserv preserves:preserv presortedingly:presorted presortedized:presorted presortedogy:presortedogi pretty:pretti prev preview
previously:previous primary:primari primeence:primeenc primefulli:prime primefulness:prime primeizing:primeiz primeness:prime primes:prime
primitives:primit principal:princip printed:print prints:print private:privat privtype:privtyp prk proallargtypes:proallargtyp
proargdefaults:proargdefault proargmodes:proargmod proargtypes:proargtyp problems:problem procedure:procedur proceed processedible:processed
processedment:processed processedous:processed processors:processor proconfigality:proconfig proconfiger:proconfig proconfigiciti:proconfig
proconfigized:proconfig produce:produc produceanci:produc produced:produc producees:produce produceic:produc producely:produc producers:produc
production:product products:product profiles:profil profiling:profil programs:program prohibition:prohibit projection:project projects:project
proleptic:prolept promise:promis promises:promis promising:promis promoteingly:promot promotely:promot promoteousli:promot promoting:promot
promotion:promot proname:pronam pronargdefaults:pronargdefault propagate:propag propagates:propag proparallel property:properti proposals:propos
proposed:propos prosqlbody:prosqlbodi prosrcate:prosrcat prosrcizing:prosrciz prosrcli:prosrc prosrcy:prosrci protects:protect provedibility:proved
provedive:proved provedli:proved provenanci:proven provenentli:proven provenical:proven proveniveness:proven proveniviti:proven provesality:proves
provesate:proves provesator:proves provesization:proves provesly:provesli provider:provid provisional:provision provisioned:provis prqual prrelid
prsheadline:prsheadlin prsnamespace:prsnamespac prsstart prstoken pruned:prune prunedance:pruned prunedational:pruned pruneded:pruned prunedent:pruned
prunedization:pruned pss pubinsert public publisher:publish pubowner:pubown punct pureeed:puree pureence:pureenc purefulli:pure pureization:pureiz
pureize:pureiz purposes:purpos pushed:push pushes:push pushing:push putanci:putanc putation:putat putement putible:putibl ql qu quadratic:quadrat
qualification:qualif qualifier:qualifi qualifiers:qualifi qualifying:qualifi quantifier:quantifi quantify:quantifi quantize:quantiz quantum
queried:queri questions:question queues:queue quirks:quirk quote:quot quoting:quot races:race rad radices:radic rails:rail raised:rais
raisingalism:raising raisingance:raising raisingement:raising raisingicate:raising raisinging:raising randence:randenc randiciti:randic
randiveness:randiv randiviti:randiv randized:randiz randomized:random ranges:rang rates:rate ratio rattle:rattl rattled:rattl rattleupence:rattleup
rattleupiviti:rattleup rattleuply:rattleupli rattleupness:rattleup rattleupogi rc reach readable:readabl readersate:readers readersative:readers
readersator:readers readersenci:readers readersentli:readers readersicity:readers readings:read readsance:readsanc readsfulness:reads
",
r"
readsible:readsibl readsizer:readsiz real rebases:rebas rebinding:rebind rebinding's:rebind rebindingative:rebinding rebindingbli:rebindingbl
rebindinged:rebinding rebindingy:rebindingi rebinds:rebind rebound receipt received:receiv receives:receiv rechecksement:rechecks
rechecksfulli:rechecks rechecksied:rechecksi rechecksize:rechecks rechecksized:rechecks recipients:recipi reciprocal:reciproc reclaim reclaims:reclaim
reclamation:reclam recognition:recognit recommendations:recommend reconstructs:reconstruct recorded:record recording:record recordset recover:recov
recoverable:recover recovered:recov recovering:recov recoversalize:recovers recoversator:recovers recoverseedly:recoverse recoversence:recovers
recoversiciti:recovers recoversiveness:recovers rectangular recurses:recurs recursive:recurs recursively:recurs recyclingator:recycling
recyclingibility:recycling recyclingment:recycling recyclings:recycl redirected:redirect redistribute:redistribut reduced:reduc reduction:reduct
reductions:reduct refer referate:refer referative:refer referator:refer reference:refer references:refer referentli:refer reflectedative:reflected
reflectedement:reflected reflectedic:reflected reflectedousness:reflected refname:refnam refresh refreshing:refresh refusals:refus
refusalsence:refusals refusalsency:refusals refusalsfulness:refusals refusalsizing:refusals refuse:refus refusing:refus refusingicate:refusing
refusingism:refusing refusingive:refusing refusingousness:refusing regclassin regclassout regcollationin regconfigin regconfigout
regdictionary:regdictionari regdictionaryin regions:region registerance:register registered:regist registerful:regist registericity:register
registerive:register registerment:register registration:registr registry:registri regnamespacein regoper:regop regoperator:regoper regprocedurein
reindex reindexed:reindex reissue:reissu reissues:reissu relallvisible:relallvis relam relaxed:relax releases:releas releasing:releas
relfilenode:relfilenod relhasrules:relhasrul relies:reli relispartition:relispartit relispopulated:relispopul relminmxid relname:relnam
relocatable:relocat relocated:reloc reloftype:reloftyp relowner:relown relpersistence:relpersist relrewrite:relrewrit reltoastrelid rely:reli
remainder:remaind remainders:remaind remaining:remain remember:rememb remote:remot removeative:remov removed:remov removedfulli:removed
removediciti:removed removediveness:removed removedize:removed removedlessli:removedless removeic:remov removeicate:remov removeive:remov
removes':remov rename:renam renamed:renam renameic:renam renameizing:renam renamelessli:renameless renameogy:renameogi renames:renam renaming:renam
render reopen reopening:reopen reorder reordering:reorder rep repair repaired:repair reparse:repars repeated:repeat repeatedly:repeat repeating:repeat
repeats:repeat repetition:repetit repinning:repin repinningency:repinning repinninger:repinning repinningies:repinningi replace:replac replaced:replac
replacement:replac replaces:replac replay replays:replay replica replicas:replica replicasality:replicas replicasanci:replicas replicased:replicas
replicate:replic replicated:replic replication:replic replies:repli reply:repli report reported:report represent:repres representable:represent
represented:repres reproduced:reproduc reproduces:reproduc reproducing:reproduc reproduction:reproduct requested:request requests:request
required:requir requirement:requir requirements:requir requires:requir reruns:rerun resamples:resampl rescanning:rescan reserved:reserv
reserved's:reserv reservedative:reserved reservedeedly:reservede reservedousness:reserved reserveds:reserv reserves:reserv reserving:reserv
resident:resid resnais:resnai resolve:resolv resolved:resolv resolves:resolv resolving:resolv resource:resourc respect respects:respect respond
responses:respons restage:restag restarting:restart restarts:restart restartsate:restarts restartseedly:restartse restartsent:restarts
restartsive:restarts restored:restor restores:restor restoring:restor restrict restricted:restrict restriction:restrict restrictive:restrict
restricts:restrict result resultate:result resultation:result resultement:result resulting:result results:result resulty:resulti retains:retain
retention:retent retrieve:retriev retrying:retri returned:return reused:reus reusedability:reused reusedational:reused reusedentli:reused
reusedes:reused reusedicate:reused reuses:reus revative:revat revent reverse:revers reversed:revers reversing:revers revert reviews:review
revocation:revoc revogy:revogi revoke:revok revoked:revok revokes:revok revolutions:revolut revs':rev rewrite:rewrit rewriter:rewrit rewrites:rewrit
rewriting:rewrit rhsful rhsness rhsor rights:right ring rivalsative:rivals rivalsement:rivals rivalsical:rivals rivalsied:rivalsi
rngcanonical:rngcanon rngsubopc ro robust rogier rolbypassrls:rolbypassrl rolconnlimit rolealiti:roleal roleator:roleat roleize:roleiz rolement
roles:role rolled:roll rolling:roll rolls:roll rolname:rolnam rolsuper:rolsup roots:root roughly:rough rounded:round roundedant:rounded
roundedational:rounded roundedence:rounded roundedicate:rounded roundedly:round rounds:round routes:rout routine:routin routines:routin
routinesation:routines routinesational:routines routinesence:routines routinesfulli:routines routinesies:routinesi routinesing:routines rows:row rpad
rr rtrim rule runner runners:runner running:run runtimeanci:runtim runtimeiciti:runtim runtimeized:runtim runtimes:runtim rust rw rx sadation:sadat
sadence:sadenc sadizing:sadiz salesenci:sales salesfulness:sales salesli salesogy:salesogi saltsalt same! sameuser:sameus sampled:sampl sampling:sampl
san sasl sat satisfied:satisfi satisfies:satisfi saturating:satur saveation:saveat savebli:savebl saveful:save saveicate:saveic saveness:save
savepoint savepoints:savepoint saves:save sawabli:sawabl sawibility:sawibl sawiciti:sawic sawize:sawiz say saying:say scaled:scale scaledabli:scaled
scaledaliti:scaled scaledency:scaled scaledful:scaled scaledness:scaled scaling:scale scanner scannerabli:scanner scannericiti:scanner
scannerizing:scanner scanneror scanning:scan scheduler:schedul schedules:schedul schema schemaabli:schemaabl schemaance:schemaanc schemaency:schemaenc
schemaizing:schemaiz schemas:schema science:scienc scientific:scientif scoped:scope script scripted:script scripts:script scriptsality:scriptsal
scriptsalize:scriptsal scriptsative:scriptsat scriptsies:scriptsi scriptsizing:scriptsiz seal sealing:seal search searchable:searchabl
searchalism:searchal searchation:searchat searchative:searchat searched:search searching:search searchive:searchiv searchizing:searchiz
secondate:second secondfulness:second secondiviti:second secondized:second secondness:second seconds:second secrets:secret secs:sec secsable:secsabl
secsate:secsat secsibility:secsibl secsized:secsiz securityational:security securityies:securityi securitylessli:securityless securityous:security
seeds:seed seen segments:segment select selectaliti:select selected:select selectenci:select selectency:select selection:select selections:select
",
r"
selectiviti:select selectivity:select selector selects:select selectser:selects selectsibility:selects selectsing:selects semialism:semial
semiative:semiat semicolons:semicolon semiive:semiiv senderability:sender senderic:sender sendericate:sender sendericiti:sender senderied:senderi
senders:sender sending:send sensitively:sensit sentinel sentinels:sentinel sentinelsanci:sentinels sentinelsies:sentinelsi sentinelsizer:sentinels
sentinelsly:sentinelsli separating:separ separators:separ seqcycle:seqcycl seqdeps:seqdep seqincrement:seqincr seqrelid seqs:seq sequencer:sequenc
sequences:sequenc sequencesible:sequences sequencesicity:sequences sequencesiveness:sequences sequencesment:sequences sequencesous:sequences
sequentially:sequenti serializability:serializ serialize:serial serializes:serial series:seri served:serv servers:server serves:serv
serviceator:servic serviceenci:servic serviceizing:servic serviceousness:servic services:servic sessions:session setancy:setanc setational:setat
seted:sete seteedly:sete setfalse:setfals setrole:setrol sets:set settings:set settled:settl settrue:settru setweight several:sever severity:sever
sfloataliti:sfloatal sfloatality:sfloatal sfloatingly:sfloat sfloatize:sfloatiz shadowed:shadow shadows:shadow shapes:shape sharding:shard shell
shipalize:shipal shipion ships:ship shorter shortest shot should! showing:show shown shrunkalism:shrunkal shrunkization:shrunkiz shrunkizer:shrunkiz
shuffles:shuffl shutdowns:shutdown shuts:shut shutting:shut sibling:sibl siblings:sibl side sigma signal signals:signal signatures:signatur
significand significant:signific signs:sign silences:silenc silently:silent silentlyaliti:silently similarities:similar similarity:similar
simple:simpl simultaneous:simultan sin since:sinc singapore:singapor singl singly:singl site sizes:size ski skies:sky skip skipped:skip skipping:skip
skips:skip skipsanci:skipsanc skipsful:skips skipsibility:skipsibl skis:ski sky sky's:ski skyability:skyabil skyal skyency:skyenci skyized:skyiz
skyogy:skyogi slash slavic slices:slice slots:slot slotted:slot smaller smith snapshots:snapshot snowball:snowbal so! sockets:socket softens:soften
someone:someon sonnet sort sortate:sortat sortent sortible:sortibl sorting:sort sortiveness:sortiv sortogy:sortogi sorts:sort sources:sourc space
spaced:space spaces:space spanish spanishative:spanish spanishator:spanish spanishful:spanish spanishing:spanish spanishization:spanish
spansanci:spansanc spansator:spansat spansness:spans spansy:spansi sparse:spars spawn spclocation:spclocat speaks:speak specific:specif
specification:specif specify:specifi specs:spec speculative:specul spelled:spell spelling:spell spellings:spell spencer spencerability:spencer
spenceral:spencer spenceranci:spencer spenceric:spencer spencericity:spencer spenceringly:spencer spikes:spike spikesalism:spikes spikesanci:spikes
spikesancy:spikes spikesedly:spikes spikesousli:spikes spilling:spill spillingence:spilling spillingentli:spilling spillingibility:spilling
spillingiveness:spilling spills:spill spine splitn splits:split splittingbli:splittingbl splittingful:splitting splittingical:splitting
splittings:split spurious spuriousancy:spurious spuriouseedly:spuriouse spuriouses:spurious spuriousfulness:spurious spuriousied:spuriousi
spuriousiviti:spurious sq sqlalchemy:sqlalchemi sqlascii sqlbase sqlstate square:squar srfedly:srfed srfization:srfizat srvoptions:srvoption ss ssl st
staattnum's:staattnum staattnumbli:staattnumbl staattnumibility:staattnum staattnumic:staattnum staattnumly:staattnum stacked:stack staging:stage
staleational:staleat staleed:stale staleence:staleenc stall stalls:stall stamp stamped:stamp stampiciti:stampic stampizer:stampiz stampment
stampness:stamp stamps:stamp standbys:standbi standbysal:standbys standbysiviti:standbys standbysized:standbys standbyslessli:standbysless
stands:stand starelid stars:star start starts:start states:state statically:static statioible:statioibl statioies:statioi statistics:statist status
statuses:status statusesanci:statuses statusesator:statuses statusesence:statuses statusesism:statuses stavalues:stavalu stawidthation:stawidth
stawidthbli:stawidthbl stawidthied:stawidthi stawidthli:stawidth stawidthor stawidthousness:stawidth stayed:stay stays:stay std stdence:stdenc stderr
stdized:stdize stemmed:stem stems:stem stillabli:stillabl stilledly:still stilleed:stille stillicate:stillic stillogi:stillog stillor
stockholmalism:stockholm stockholmfulness:stockholm stockholmiciti:stockholm stockholmingly:stockholm stockholmous:stockholm stopped:stop
stoppingality:stopping stoppinging:stopping stoppingize:stopping stoppinglessli:stoppingless stoppingousness:stopping stops:stop stopsate:stopsat
stopses:stops stopsingly:stops str straddle:straddl straight stream streamed:stream streams:stream streamsalism:streamsal streamsator:streamsat
streamsiciti:streamsic streamsingly:streams streamsogy:streamsogi strength string strings:string strip strips:strip stripsative:stripsat
stripsence:stripsenc stripsiviti:stripsiv stripsogy:stripsogi struct structural:structur structured:structur stubs:stub stxkeys:stxkey stxstattarget
style styled:style styledenci:styled styledfulness:styled stylediciti:styled styledicity:styled styledogy:styledogi styles:style subbinary:subbinari
subexpressions:subexpress subfailover:subfailov subjects:subject submatch subowner:subown subpasswordrequired:subpasswordrequir subplan subs:sub
subscribe:subscrib subscriber:subscrib subscripting:subscript subsets:subset subskiplsn subslotname:subslotnam substituting:substitut
substitution:substitut subtracting:subtract subtraction:subtract subtransaction:subtransact subtree:subtre subworded:subword subwordful:subword
succeed succeeded:succeed success successful:success suched:such suchency:suchenc suchicity:suchic suchs':such suffice:suffic suffix suggests:suggest
suitable:suitabl suite:suit sum sumcount summarised:summaris summarizes:summar summed:sum summerabli:summer summeration:summer summerency:summer
summerical:summer summerive:summer sums:sum superuser:superus superuserable:superuser superuserance:superuser superusered:superus superusering:superus
superuseriviti:superuser superusery:superuseri supervisor supplied:suppli supplies:suppli supply:suppli supplyinged:supplying supplyinges:supplying
supplyingly:suppli supported:support supports:support suppressed:suppress surely:sure surprising:surpris surveyation:survey surveyative:survey
surveyentli:survey surveyfulness:survey surveyingly:survey surveylessli:surveyless surviving:surviv survivors:survivor swallows:swallow swapped:swap
swaps:swap swarm switch sxact sydney symbolic:symbol symbolsabli:symbols symbolsentli:symbols symbolsingly:symbols symbolslessli:symbolsless
symbolsment:symbols symmetric:symmetr synced:sync synchronization:synchron synonyms:synonym syntax syntaxency:syntax syntaxion syntaxive:syntax
syntaxizing:syntax syntaxous:syntax synthetic:synthet sysality:sysal sysation:sysat sysational:sysat sysbench sysiveness:sysiv system
systemabli:system systemator:system systemeed:systeme ta tabc tablename:tablenam tablespace:tablespac tabs:tab tabsable:tabsabl tabsousness:tabsous
",
r"
tagged:tag tags:tag taints:taint takeover:takeov takeover's:takeov takeoverability:takeover takeoveraliti:takeover takeoverence:takeover
takeoverful:takeov takeovericiti:takeover takes:take talks:talk tamper tan tanh targetation:target targeted:target targetedly:target
targetibility:target targeting:target targetive:target targets:target tcpical tcpied:tcpi tellerance:teller tellered:teller tellerful:teller
tellerizing:teller tellerli:teller tellerogy:tellerogi tellers:teller template:templat temporalabli:temporal temporalal:temporal
temporalement:temporal temporalentli:temporal temporalism:tempor temporaliviti:temporal temporaries:temporari temporarily:temporarili
temporary:temporari tens:ten terminal:termin terminate:termin terminated:termin termsicate:termsic termsied:termsi termsor termsy:termsi
testable:testabl testing:test tg tgdeferrable:tgdeferr tgisinternal:tgisintern tgnewtable:tgnewtabl tgoldtable:tgoldtabl tgparentid tgt tgtype the!
there! therefore:therefor theyeed:theye theyenci:theyenc theyfulli:they thing this! those! thousands:thousand threads:thread threshold
thresholds:threshold through! thurs:thur thusance:thusanc thusence:thusenc thuses:thuse thusized:thusiz thusogy:thusogi tic tick ticket ticks:tick
ticksaliti:ticksal ticksence:ticksenc ticksize:ticksiz tidable:tidabl tidational:tidat tidfulness:tid tidize:tidiz tidment tidout tiers:tier ties:tie
tig tightly:tight tilde:tild tildeing:tild tildes':tild timed:time timelines:timelin timeouts:timeout timezonesable:timezones timezonesentli:timezones
timezonesets:timezoneset timezonesibility:timezones timezonesiciti:timezones timezonesization:timezones timezonesness:timezones tinyicate:tinyic
tinying:tini tinyousness:tinyous tionalaliti:tional tionalic:tional tionalized:tional tionalness:tional tionals':tional tionaly:tionali tip title:titl
tmplnamespace:tmplnamespac to! today toggle:toggl token tokenizing:token tokens:token tokidability:tokid tokideed:tokide tokides:tokid tokidly:tokid
tokidment:tokid told tolerate:toler tombstone:tombston too! toolchain topic touching:touch touchingational:touching touchinger:touching toward
towards:toward tp tqx tracebli:tracebl traceizing:traceiz traceousness:traceous tracked:track tracking:track tracks:track trail trailing:trail
transactionally:transact transactionid transient transition:transit transitions:transit translate:translat translation:translat transmits:transmit
transplant transports:transport transpose:transpos trap treated:treat treatingbli:treatingbl treatingic:treating treatingive:treating
treatingness:treating treatsbli:treatsbl treatsized:treatsiz treatsogy:treatsogi trees:tree trials:trial tries:tri trigger triggerant:trigger
triggerement:trigger triggers:trigger triggers':trigger trigramate:trigram trigramation:trigram trigrames:trigram troubled:troubl truncates:truncat
trusts:trust trustsanci:trustsanc trustsate:trustsat trustsingly:trusts trustsion tsquery:tsqueri tsrange:tsrang tstz tstzrange:tstzrang ttru ttrue
tues:tue tuesday's:tuesday tuesdayibility:tuesday tuesdayical:tuesday tuesdayion tuesdayousness:tuesday tunes:tune tuning:tune tuples:tupl turned:turn
twice twins:twin two twoancy:twoanci twoiveness:twoiv twoogi txn tying:tie typarray typbasetype:typbasetyp typcollation:typcol type typealism:typeal
typeative:typeat typed:type typelem typeof typinput typmods:typmod typname:typnam typoutput typowner:typown typtype:typtyp typtypealism:typtyp
typtypeator:typtyp typtypeer:typtyp typtypeism:typtyp typtypelessli:typtypeless ubstring:ubstr ubstringal:ubstring ubstringalize:ubstring
ubstringed:ubstring ubstringentli:ubstring ubstringer:ubstring ubstringful:ubstring ubuntu udt uescape:uescap uescapeation:uescap uescapeative:uescap
uescapefulness:uescap uescapeogy:uescapeogi ugli:ug ugly:ugli uint ulaanbaatar umuser:umus umuseralism:umuser umuserational:umuser umuserator:umuser
umuserizing:umuser unaccented:unacc unbounded:unbound unchanged:unchang uncommitted:uncommit unconditional:uncondit unconstrained:unconstrain
undefined:undefin undefinedant:undefined undefinedentli:undefined undefinediviti:undefined undefinedized:undefined undefinedousli:undefined under!
underscore:underscor underscores:underscor undershoots:undershoot undoalize:undoal undoative:undoat undofulli:undo undoicate:undoic undos':undo
unescape:unescap unescaped:unescap unexecuted:unexecut unifies:unifi unify:unifi unindexed:unindex unioned:union unissued:unissu unit units:unit
universally:univers unknown unknownin unknowninizer:unknownin unknowninousli:unknownin unlike:unlik unlink unlinked:unlink unlinking:unlink
unlocked:unlock unnecessary:unnecessari unordered:unord unpack unpin unpinned:unpin unpredictable:unpredict unprivileged:unprivileg
unprotected:unprotect unproved:unprov unquote:unquot unquotes:unquot unreach unreachable:unreach unreached:unreach unrecorded:unrecord
unreferenced:unreferenc unregistered:unregist unrestricted:unrestrict unsafe:unsaf unsorted:unsort untimed:untim untimedbli:untimedbl
untimededly:untimed untimedeedly:untimede untimedful:untimed untimedlessli:untimedless untrusted:untrust untyped:untyp unusable:unus
unusableabli:unusabl unusablebli:unusablebl unusableency:unusabl unusableing:unus unusablelessli:unusableless unused:unus unusual:unusu
unverified:unverifi unwritten updated:updat updatedalism:updated updatedency:updated updatedent:updated updateder:updated updatedizer:updated
updatedy:updatedi upgraded:upgrad uppercase:uppercas upserts:upsert us usebypassrls:usebypassrl useconfig usename:usenam user userepl userid
username:usernam usernames:usernam usize:usiz usual usuallyalize:usually usuallyance:usually usuallyate:usually usuallyator:usually usuallyedly:usual
usuallyogy:usuallyogi utilities:util vacancy:vacanc vacant vacuumed:vacuum vacuuming:vacuum vacuumingance:vacuuming vacuumingeed:vacuuminge
vacuumingement:vacuuming vacuumingion vacuumingized:vacuuming val validated:valid validates:valid validating:valid validation:valid validity:valid
valiveness:valiv valiviti:valiv valizer:valiz value:valu valuntil vanished:vanish varchar variable:variabl variants:variant varies:vari vars:var
vartype:vartyp varying:vari vbad vectorsational:vectors vectorser:vectors vectorsive:vectors vectorsizing:vectors ver verbatim verbauwhede:verbauwhed
vered:vere vericity:veric veries:veri verification:verif verifiers:verifi verify:verifi verize:veriz vers':ver versions:version very! viable:viabl
view viewname:viewnam views:view violated:violat violates:violat violation:violat virtual virtualxid visibility:visibl visible:visibl visibly:visibl
vladivostok voiding:void voids:void volume:volum vote vowels:vowel vowelsal:vowels vowelsance:vowels vowelsfulli:vowels vowelsiciti:vowels vtrue
waiter waits:wait wakeal wakeance:wakeanc wakeation:wakeat wakeicate:wakeic waking:wake walk walsender:walsend warm warning:warn warnings:warn way wd
we! weekator:weekat weeker weekive:weekiv weeklessli:weekless weigh weight wellement wellicate:wellic wellingly:well welliveness:welliv
wellized:welliz wells':well wereal wereative:wereat wereence:wereenc wereent what! whatever:whatev whenever:whenev where! wherever:wherev whether
",
r"
whetheral:whether whetheralize:whether whetherousli:whether whethers:whether whethery:whetheri whole whom! why! widening:widen widths:width
widthseed:widthse widthsicate:widthsic widthsied:widthsi widthsize:widthsiz widthsizing:widthsiz wild wildcards:wildcard will! willanci:willanc
willfulness:will willive:williv wins:win winter with! within without worker workspace:workspac workspaces:workspac workstreams:workstream
worktables:worktabl wrapped:wrap wraps:wrap writelnational:writeln writelneed:writelne writelnentli:writeln writelnment:writeln writelnousness:writeln
writing:write wrong www xad xaf xdigit xedable:xedabl xedational:xedat xedence:xedenc xedies:xedi xedizing:xediz xef xi xidation:xidat xider
xides:xide xidicate:xidic xidism xml xmlexists:xmlexist xmlforest xmlnamespaces:xmlnamespac xmlpi xmlrootabli:xmlrootabl xmlrootal
xmlrootaliti:xmlrootal xmlrootes:xmlroot xmlrootive:xmlrootiv xmlserialize:xmlserial xysum y yakutsk year yes yesterday yieldingfulli:yielding
yieldingism:yielding yieldingogy:yieldingogi yieldingy:yieldingi you! your! yourself! youth zero's:zero zeroed:zero zeroedly:zero zeroeed:zeroe
zeroes:zero zipal zipbli:zipbl zipicate:zipic zipogy:zipogi zstdalize:zstdaliz zstdancy:zstdanci zstdfulness:zstdful zstdible:zstdibl
",
];
